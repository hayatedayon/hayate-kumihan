//! 文書が指定するスタイルシートを探す。

use super::*;
use crate::book::MAX_ENTRY_BYTES;

/// One stylesheet reference inside a document, in document order.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum StyleRef {
    Link { href: String, media: Option<String> },
    Inline { css: String, media: Option<String> },
}

/// [`style_refs_prepared`] の結果。
pub(crate) struct StyleRefs {
    /// 文書の順の参照。
    pub(crate) refs: Vec<StyleRef>,
    /// `refs` のうち頭にある物の数。
    pub(crate) head: usize,
    /// 章の `<base>`。
    pub(crate) base: Option<Base>,
    /// `base` を当てる最初の参照の番号。`<base>` が本文にしか無い章は、頭の参照には当てない。
    pub(crate) base_from: usize,
}

/// Stylesheets a document declares for itself: `<link
/// rel="stylesheet">` (alternate sheets are not applied) and
/// `<style>` elements, in document order. A `type` other than CSS
/// is skipped, and so is anything in a part that the text reader
/// drops (comments, `template`, unchosen `epub:switch` branches).
/// At most `max` references are returned.
///
/// `cleaned` は本文を読むのと同じ下ごしらえを通した字で、同じ区切り方で読む。
///
/// 頭は `body` の開きタグまで。`body` の無い文書、根が `svg` の文書、頭に土台を置く `<base>` の
/// ある章は、全部の参照を頭に数える。頭と本文を分けて使うのは EPUB だけ。
///
/// 土台は、同じ読みで見つけた章の `<base>`（[`Base::find`] と同じ物）で、参照には当てていない。
pub(crate) fn style_refs_prepared(chapter_href: &str, cleaned: &str, max: usize) -> StyleRefs {
    let mut refs = Vec::new();
    let mut lexer = Lexer::new(cleaned);
    // 読んでいる途中の `<style>` の、中身と `media`。
    let mut style: Option<(String, Option<String>)> = None;
    // `base` のタグがある章だけ、土台を読む。
    let mut based = false;
    // `body` の開きタグが来た時の、その位置と参照の数。
    let mut body = None;
    // 根の要素をもう見たか。`!DOCTYPE` のような宣言は要素でない。
    let mut seen_root = false;
    // 根が `svg` の文書は、`body` という名の要素があっても分けない。
    let mut svg_root = false;
    while let Some(lexeme) = lexer.next_lexeme() {
        let tag = lexer.body(&lexeme);
        if let Some((mut css, media)) = style.take() {
            css.push_str(lexeme.text);
            // 接頭辞の付いた `style`（`svg:style`）の中身は字のままにならず、CDATA の区画が塊になる。
            if lexeme.kind == LexemeKind::CdataSection {
                css.push_str(lexer.literal(&lexeme).unwrap_or_default());
                style = Some((css, media));
                continue;
            }
            if tag.is_some_and(|tag| tag.starts_with('/') && tag_local_name(tag) == "style") {
                let mut css = css.trim();
                if let Some(inner) = css
                    .strip_prefix("<![CDATA[")
                    .and_then(|c| c.strip_suffix("]]>"))
                {
                    css = inner;
                }
                if refs.len() < max && css.len() <= MAX_ENTRY_BYTES as usize {
                    refs.push(StyleRef::Inline {
                        css: css.to_string(),
                        media,
                    });
                }
                continue;
            }
            // 閉じタグでない塊が来た `style` は使わず、その塊はふつうに読む。
        }
        let Some(tag) = tag else { continue };
        if tag.starts_with('/') {
            continue;
        }
        let name = tag_local_name(tag);
        based |= name == "base";
        if !seen_root && !tag.starts_with(['!', '?']) {
            seen_root = true;
            svg_root = name == "svg";
        }
        if body.is_none() && !svg_root && name == "body" {
            body = Some((lexeme.start, refs.len()));
        }
        if !(name == "link" || name == "style") || !is_css_type(tag) {
            continue;
        }
        let media = tag_attr(tag, "media").map(|m| m.into_owned());
        if name == "style" {
            // 中身は、開きタグの後ろから閉じタグまで。閉じるタグが無ければ使わない。
            if !tag.ends_with('/') {
                style = Some((String::new(), media));
            }
            continue;
        }
        let rel = tag_attr(tag, "rel")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let rels: Vec<&str> = rel.split_whitespace().collect();
        if rels.contains(&"stylesheet") && !rels.contains(&"alternate") {
            if let Some(href) = tag_attr(tag, "href") {
                if refs.len() < max {
                    refs.push(StyleRef::Link {
                        href: href.into_owned(),
                        media,
                    });
                }
            }
        }
    }
    let base = based.then(|| Base::find(chapter_href, cleaned)).flatten();
    let mut found = StyleRefs {
        head: refs.len(),
        base_from: 0,
        refs,
        base,
    };
    // 頭の決めに効くのは、`body` より前の `<base>` だけ。章を頭だけ読んでも同じ答えになる。
    if let Some((at, head)) = body {
        let head_based = based && Base::find(chapter_href, &cleaned[..at]).is_some();
        if !head_based {
            found.head = head;
            found.base_from = head;
        }
    }
    found
}

/// `link`・`style` の `type` が CSS を指すか。指定が無いか空なら CSS。
fn is_css_type(tag: &str) -> bool {
    tag_attr(tag, "type").is_none_or(|t| {
        let essence = t.split(';').next().unwrap_or_default().trim();
        essence.is_empty() || essence.eq_ignore_ascii_case("text/css")
    })
}
