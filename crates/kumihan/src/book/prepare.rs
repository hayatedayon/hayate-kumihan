//! 章ごとの CSS と `epub:type` を、章の本文から準備する。シートの読み方は呼ぶ側が渡す。

use crate::book::*;
use crate::chapter_fonts::{
    import_target, DataFonts, Declaration, Declarations, FontOrders, MAX_CHAPTER_STYLE_REFS,
    MAX_IMPORT_DEPTH,
};
use crate::css::media_may_match;
use crate::html::*;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// All `epub:type` values in a document, deduplicated in
/// document order, and whether any was left out: at most 256 values of at most
/// 128 bytes each are kept. A lightweight attribute scan; the
/// full parse keeps per-element types in `ElemRef`.
pub(crate) fn scan_epub_types(xhtml: &str) -> (Vec<String>, bool) {
    let mut types: Vec<String> = Vec::new();
    let mut rest = xhtml;
    let mut left_out = false;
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
            if value.len() > 128 {
                left_out = true;
            } else if !types.iter().any(|t| t == value) {
                if types.len() >= 256 {
                    return (types, true);
                }
                types.push(value.to_string());
            }
        }
        rest = &after_eq[1 + end..];
    }
    (types, left_out)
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
    pub(crate) chapter_css: Vec<Option<Arc<str>>>,
    /// どれかの章の CSS が縦書きを指すか。
    pub(crate) vertical: bool,
    /// 章ごとの `@font-face` の宣言の並びと、登録しないシート。本全体の並びは
    /// [`book_font_order`] で足す。
    pub(crate) font_orders: FontOrders,
}

/// 章の `<link>`・`<style>`・`@import` をたどり、章ごとの CSS をつなぐ。
///
/// `read` は本の中のパスのシートを引くだけで、同じパスには 1 度しか呼ばない。読んだシートは
/// `css_files` に足す（`@font-face` の解決で使う）。`css_files` にもうあるシートは引かない。
/// `<style>` と、ここで引いたシートが `data:` で持つ字体は `data_fonts` に控える。本の字体に足すのは
/// 呼ぶ側。
/// 合計の上限と、読めなかったシートの知らせはここで扱う。
pub(crate) fn chapter_css(
    chapters: &[ChapterPart],
    css_files: &mut Vec<(String, String)>,
    data_fonts: &mut DataFonts,
    warnings: &mut Warnings,
    read: &mut dyn FnMut(&str) -> SheetRead,
) -> Result<PreparedCss> {
    let mut chapter_css: Vec<Option<Arc<str>>> = Vec::with_capacity(chapters.len());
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
    let mut style_faces = StyleFaces::default();
    let mut font_orders = FontOrders::default();
    let mut sheet_faces = SheetFaces::default();
    let mut matched: HashSet<String> = HashSet::new();
    let mut unmatched: HashSet<String> = HashSet::new();
    // 同じ参照の並びを持つ章は、つないだ CSS も同じになる。全部の章が同じ大きな CSS を
    // `<link>` する本で、章ごとに読み直し・つなぎ直し・空白の除去を繰り返さないよう、
    // 1 度つないだ結果を覚えておく。
    let mut joined_cache: HashMap<(Option<String>, Vec<StyleRef>), JoinedChapterCss> =
        HashMap::new();
    for (chapter_index, chapter) in chapters.iter().enumerate() {
        crate::cancel::check()?;
        // 1 つ多く読んで、上限で切ったかを知る。
        let (mut refs, base_left_out) = based_style_refs(chapter, MAX_CHAPTER_STYLE_REFS + 1);
        if base_left_out {
            let kind = BookWarningKind::LimitReached(crate::Limit::BaseReferences);
            warnings.push(kind, Some(&chapter.href));
        }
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
                    font_orders
                        .chapters
                        .insert(chapter.href.clone(), Arc::clone(&known.order));
                    let shared = chapter_css[source].clone();
                    chapter_css.push(shared);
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
        let mut order: Vec<Declaration> = Vec::new();
        for style_ref in refs {
            let (css_text, base_href, media) = match style_ref {
                StyleRef::Inline { css, media } => {
                    let mut css = css.clone();
                    data_fonts.take_style(&chapter.href, &mut css);
                    (css, chapter.href.clone(), media.clone())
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
                        data_fonts,
                        &full,
                    );
                    match text {
                        Some(css) => (css, full, media),
                        None => continue,
                    }
                }
            };
            let mut load = |href: &str| -> Option<String> {
                load_sheet(
                    read,
                    &mut raw_cache,
                    css_files,
                    &mut linked_css_bytes,
                    data_fonts,
                    href,
                )
            };
            let applies = media.as_deref().is_none_or(media_may_match);
            let inline = matches!(style_ref, StyleRef::Inline { .. });
            if !inline {
                let set = if applies {
                    &mut matched
                } else {
                    &mut unmatched
                };
                set.insert(base_href.clone());
            }
            let mut visited = vec![base_href.clone()];
            let expanded = expand_css_imports(
                &css_text,
                &base_href,
                0,
                &mut visited,
                &mut load,
                &mut too_deep,
                &mut |href, css, holds| {
                    let holds = holds && applies;
                    let set = if holds { &mut matched } else { &mut unmatched };
                    set.insert(href.to_string());
                    if holds {
                        let faces = sheet_faces.of(href, css, &mut font_orders.declarations);
                        order.extend_from_slice(&faces);
                    }
                },
            );
            if applies {
                match style_ref {
                    StyleRef::Link { .. } => {
                        let known_as = &mut font_orders.declarations;
                        let faces = sheet_faces.of(&base_href, &css_text, known_as);
                        order.extend_from_slice(&faces);
                    }
                    StyleRef::Inline { .. } => {
                        let known_as = &mut font_orders.declarations;
                        let bytes = &mut linked_css_bytes;
                        match style_faces.add(&chapter.href, &css_text, bytes, known_as) {
                            Some(faces) => order.extend_from_slice(&faces),
                            None => warnings.push(past_budget, Some(&chapter.href)),
                        }
                    }
                }
            }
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
        let order: Arc<[Declaration]> = order.into();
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
                    order,
                },
            );
            continue;
        }
        chapter_css_bytes += len;
        // `<style>` を持つ章は章ごとにつなぐ。中身が直前の章と同じなら、1 つを分け合う。
        let joined = match chapter_css.last().and_then(Option::as_ref) {
            Some(last) if **last == *joined => Arc::clone(last),
            _ => joined.into(),
        };
        chapter_css.push(Some(joined));
        font_orders
            .chapters
            .insert(chapter.href.clone(), Arc::clone(&order));
        joined_cache.insert(
            cache_key,
            JoinedChapterCss {
                len,
                vertical: vertical_here,
                too_deep,
                source: Some(chapter_index),
                order,
            },
        );
    }

    font_orders.unlinked = css_files.iter().any(|(href, css)| {
        !matched.contains(href) && !unmatched.contains(href) && may_declare_fonts(css)
    });
    // `<style>` の字体の宣言は、シートの後ろに足す。同じ指定の字体はシートが先、次に前の章。
    css_files.append(&mut style_faces.files);

    // リンクか `@import` が指していて、取れなかったシート。
    let mut skipped: Vec<(String, BookWarningKind)> = raw_cache
        .into_iter()
        .filter_map(|(href, sheet)| Some((href, sheet.err()?)))
        .collect();
    skipped.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    for (href, kind) in &skipped {
        warnings.push(*kind, Some(href));
    }
    font_orders.skipped = &unmatched - &matched;
    Ok(PreparedCss {
        chapter_css,
        vertical,
        font_orders,
    })
}

/// 章が読む CSS を、同じファイルは 1 度だけ読んで返す。読んだ量の合計が
/// `MAX_TOTAL_CHAPTER_CSS_BYTES` を超えるファイルは、無いものとして扱う。
fn load_sheet(
    read: &mut dyn FnMut(&str) -> SheetRead,
    raw_cache: &mut HashMap<String, std::result::Result<String, BookWarningKind>>,
    css_files: &mut Vec<(String, String)>,
    linked_bytes: &mut usize,
    data_fonts: &mut DataFonts,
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
        SheetRead::Found(mut css) => {
            // 上限は、埋め込みの字体を抜いた大きさで数える。
            data_fonts.take(href, &mut css);
            if over(css.len() as u64) {
                Err(past_budget)
            } else {
                Ok(css)
            }
        }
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

/// `css` に `@font-face` の規則がありうるか。名前は大文字でも、エスケープでも書ける。
pub(crate) fn may_declare_fonts(css: &str) -> bool {
    let name = b"@font-face";
    css.contains('@')
        && (css.contains('\\')
            || css
                .as_bytes()
                .windows(name.len())
                .any(|window| window.eq_ignore_ascii_case(name)))
}

/// シートの `@font-face` の控え。同じ名前のシートは 1 度だけ読む。
#[derive(Default)]
struct SheetFaces(HashMap<String, Arc<[Declaration]>>);

impl SheetFaces {
    fn of(&mut self, href: &str, css: &str, known_as: &mut Declarations) -> Arc<[Declaration]> {
        if let Some(known) = self.0.get(href) {
            return Arc::clone(known);
        }
        let faces = declarations(href, css, known_as);
        self.0.insert(href.to_string(), Arc::clone(&faces));
        faces
    }
}

/// `css` が宣言する字体の控え。
fn declarations(href: &str, css: &str, known_as: &mut Declarations) -> Arc<[Declaration]> {
    if !may_declare_fonts(css) {
        return Arc::default();
    }
    crate::css::StyleSheet::font_faces_of(css)
        .iter()
        .map(|face| known_as.number(href, face))
        .collect()
}

/// `@font-face` を持つ章の `<style>`。字体の登録に使うので、章のファイル名（`src` を解く基準）と
/// `@font-face` の規則の文を持つ。同じフォルダの章が同じ宣言を持つときは、最初の 1 つだけを持つ。
#[derive(Default)]
struct StyleFaces {
    files: Vec<(String, String)>,
    /// 見た中身（フォルダと中身）と、その宣言。
    texts: HashMap<(String, String), Arc<[Declaration]>>,
    /// 持った宣言の並び。
    faces: HashSet<Arc<[Declaration]>>,
}

impl StyleFaces {
    /// `css` が宣言する字体の控えを返し、字体があれば規則の文を持つ。CSS の合計の上限で持てない
    /// ときは `None`。
    fn add(
        &mut self,
        href: &str,
        css: &str,
        css_bytes: &mut usize,
        known_as: &mut Declarations,
    ) -> Option<Arc<[Declaration]>> {
        if !may_declare_fonts(css) {
            return Some(Arc::default());
        }
        let dir = href.rfind('/').map_or("", |at| &href[..at]);
        let key = (dir.to_string(), css.to_string());
        if let Some(known) = self.texts.get(&key) {
            return Some(Arc::clone(known));
        }
        let (found, rules) = crate::css::StyleSheet::font_face_rules(css);
        let faces: Arc<[Declaration]> = found
            .iter()
            .map(|face| known_as.number(href, face))
            .collect();
        // 章ごとの規則だけが違う本で、宣言の同じ `<style>` を何度も持たない。
        if !faces.is_empty() && !self.faces.contains(&faces) {
            if css_bytes.saturating_add(rules.len()) > MAX_TOTAL_CHAPTER_CSS_BYTES {
                return None;
            }
            *css_bytes += rules.len();
            self.faces.insert(Arc::clone(&faces));
            self.files.push((href.to_string(), rules));
        }
        self.texts.insert(key, Arc::clone(&faces));
        Some(faces)
    }
}

/// 本全体の CSS で組む章の `@font-face` の宣言の並び。章の `<style>` の項目（名前が章のファイル名）と、
/// `skipped` のシートは数えない。
pub(crate) fn book_font_order(
    css_files: &[(String, String)],
    chapters: &[ChapterPart],
    skipped: &HashSet<String>,
    known_as: &mut Declarations,
) -> Arc<[Declaration]> {
    if !css_files.iter().any(|(_, css)| may_declare_fonts(css)) {
        return Arc::default();
    }
    let chapters: HashSet<&str> = chapters.iter().map(|c| c.href.as_str()).collect();
    let mut sheets: HashMap<&str, &str> = HashMap::new();
    for (href, css) in css_files {
        if !chapters.contains(href.as_str()) {
            sheets.entry(href.as_str()).or_insert(css.as_str());
        }
    }
    let mut faces = SheetFaces::default();
    let mut order = Vec::new();
    // 本全体の CSS は同じ名前で何枚もあるので、名前で引かずに 1 枚ずつ読む。
    for (href, css) in css_files {
        if chapters.contains(href.as_str()) || skipped.contains(href) {
            continue;
        }
        expand_css_imports(
            css,
            href,
            0,
            &mut vec![href.clone()],
            &mut |href| sheets.get(href).map(|css| (*css).to_string()),
            &mut false,
            &mut |imported, css, holds| {
                if holds {
                    order.extend_from_slice(&faces.of(imported, css, known_as));
                }
            },
        );
        order.extend_from_slice(&declarations(href, css, known_as));
    }
    order.into()
}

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
    /// `@font-face` の宣言の並び。
    order: Arc<[Declaration]>,
}

/// 章の `<link>` と `<style>`。章に `<base>` があれば、参照に当てる。真は、`<base>` が上限を超えて、
/// 当てなかった参照がある。本文の参照が上限より多く増える章も真になる。
fn based_style_refs(chapter: &ChapterPart, max: usize) -> (Vec<StyleRef>, bool) {
    let cleaned = prepare(&chapter.xhtml);
    let (mut refs, base) = style_refs_prepared(&chapter.href, &cleaned, max);
    let Some(base) = base else {
        return (refs, false);
    };
    // 本文が土台を使わない章では、`<link>` と `<style>` にも当てない。
    let base = base.for_text(&cleaned);
    if base == Base::LeftOut {
        return (refs, true);
    }
    let mut left = Allowance::new(chapter.xhtml.len());
    for style_ref in &mut refs {
        match style_ref {
            StyleRef::Link { href, .. } => {
                if let Cow::Owned(changed) = base.resource_within(href, &mut left) {
                    *href = changed;
                }
            }
            StyleRef::Inline { css, .. } => {
                if let Cow::Owned(changed) = base.css_within(css, &mut left) {
                    *css = changed;
                }
            }
        }
    }
    (refs, left.used_up || base == Base::LeftOut)
}

/// コメントと文字列の外の、最初の `@import` の位置。
fn find_import(css: &str) -> Option<usize> {
    let bytes = css.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                at = css[at + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |end| at + 4 + end);
            }
            quote @ (b'"' | b'\'') => {
                at += 1;
                while at < bytes.len() && bytes[at] != quote && bytes[at] != b'\n' {
                    at += 1 + usize::from(bytes[at] == b'\\');
                }
                at += 1;
            }
            b'\\' => at += 2,
            b'@' if bytes[at..].starts_with(b"@import") => return Some(at),
            _ => at += 1,
        }
    }
    None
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
    visit: &mut dyn FnMut(&str, &str, bool),
) -> String {
    if !css.contains("@import") {
        return css.to_string();
    }
    if depth > MAX_IMPORT_DEPTH {
        *too_deep = true;
        return css.to_string();
    }
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(pos) = find_import(rest) {
        out.push_str(&rest[..pos]);
        let stmt = &rest[pos..];
        let Some(semi) = stmt.find(';') else {
            out.push_str(stmt);
            return out;
        };
        let statement = &stmt[..semi];
        rest = &stmt[semi + 1..];
        let target = import_target(statement);
        let Some(target) = target else { continue };
        if is_external_sheet(&target) {
            continue;
        }
        let href = resolve(base_href, &target);
        if visited.contains(&href) {
            continue;
        }
        let Some(sheet) = load(&href) else { continue };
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
        let applies = media_may_match(&media);
        visited.push(href.clone());
        // 読み込んだ先の後に、読み込んだシートを知らせる（重なりの順）。
        let expanded = expand_css_imports(
            &sheet,
            &href,
            depth + 1,
            visited,
            load,
            too_deep,
            &mut |href, css, holds| visit(href, css, holds && applies),
        );
        visit(&href, &sheet, applies);
        visited.pop();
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
