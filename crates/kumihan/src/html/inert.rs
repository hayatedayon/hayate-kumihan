//! 本文を読む前の下ごしらえ。コメントを除き、`epub:switch` を選んだ枝に置き換え、
//! `epub:trigger` と `<template>` を除く。残すのは元の章の範囲の並びで、除く所が無ければ章を借りる。

use std::borrow::Cow;

use super::*;

/// 要素の木と本文の読みが同じ木を見るように、どちらよりも先に通す。
pub(super) fn prepare(xhtml: &str) -> Cow<'_, str> {
    match without_comments(xhtml) {
        Cow::Borrowed(s) => without_inert(s),
        Cow::Owned(mut s) => match without_inert(&s) {
            Cow::Borrowed(kept) => {
                // 借りて返すのは、先頭から続く部分だけ（`Splice::finish`）。
                debug_assert!(std::ptr::eq(kept.as_ptr(), s.as_ptr()));
                let len = kept.len();
                s.truncate(len);
                Cow::Owned(s)
            }
            Cow::Owned(out) => Cow::Owned(out),
        },
    }
}

/// 元の文字の範囲を、前から順に残していく。先頭から続く範囲だけのうちは、確保しない。
struct Splice<'a> {
    src: &'a str,
    /// 先頭から切れ目なく残した長さ（`out` が無いうちだけ意味がある）。
    prefix: usize,
    out: Option<String>,
}

impl<'a> Splice<'a> {
    fn new(src: &'a str) -> Self {
        Splice {
            src,
            prefix: 0,
            out: None,
        }
    }

    fn keep(&mut self, from: usize, to: usize) {
        if from == to {
            return;
        }
        let src = self.src;
        match &mut self.out {
            None if from == self.prefix => self.prefix = to,
            out => out
                .get_or_insert_with(|| {
                    let mut s = String::with_capacity(src.len());
                    s.push_str(&src[..self.prefix]);
                    s
                })
                .push_str(&src[from..to]),
        }
    }

    fn finish(self) -> Cow<'a, str> {
        match self.out {
            Some(out) => Cow::Owned(out),
            None => Cow::Borrowed(&self.src[..self.prefix]),
        }
    }
}

/// コメントを除く。タグの中と、CDATA・`script`・`style` の中身は残す。
pub(crate) fn without_comments(xhtml: &str) -> Cow<'_, str> {
    if !xhtml.contains("<!--") {
        return Cow::Borrowed(xhtml);
    }
    let mut out = Splice::new(xhtml);
    let mut kept = 0;
    let mut lexer = Lexer::new(xhtml, COMMENTS);
    while let Some(lexeme) = lexer.next_lexeme() {
        if lexeme.kind == LexemeKind::Comment {
            out.keep(kept, lexeme.start);
            kept = lexeme.end;
        }
    }
    out.keep(kept, xhtml.len());
    out.finish()
}

/// `epub:switch` の枝の中の読み直しは、この段数まで。
const MAX_SWITCH_DEPTH: usize = 8;

/// 下ごしらえが対応を取る名前。
const NAMES: [&str; 5] = [
    "template",
    "epub:switch",
    "epub:trigger",
    "epub:case",
    "epub:default",
];
const TEMPLATE: usize = 0;
const SWITCH: usize = 1;
const TRIGGER: usize = 2;
const CASE: usize = 3;
const DEFAULT: usize = 4;

/// 除く所があるかもしれない文字か。大文字だけで書かれた名前は見ない。
fn may_hold_inert(s: &str) -> bool {
    s.contains("switch") || s.contains("template") || s.contains("trigger")
}

fn without_inert(xhtml: &str) -> Cow<'_, str> {
    if !may_hold_inert(xhtml) {
        return Cow::Borrowed(xhtml);
    }
    let spans = NextTags::scan(xhtml, INERT, NAMES.len(), |tag| {
        let closing = tag.starts_with('/');
        if !closing && tag.trim_end().ends_with('/') {
            return None;
        }
        let name = qname_slice(tag);
        NAMES
            .iter()
            .position(|n| name.eq_ignore_ascii_case(n))
            .map(|id| (id, closing))
    });
    let inert = Inert { src: xhtml, spans };
    let mut out = Splice::new(xhtml);
    inert.keep(0, xhtml.len(), 0, &mut out);
    out.finish()
}

struct Inert<'a> {
    src: &'a str,
    spans: NextTags,
}

impl Inert<'_> {
    /// `pos` から始まる要素の終わり。`limit` を超える閉じタグは、無いものとする。
    fn end(&self, name: usize, pos: usize, limit: usize) -> Option<usize> {
        self.spans.end_after(name, pos).filter(|&end| end <= limit)
    }

    /// `from..to` のうち、読む所を `out` に残す。`depth` は枝の中の読み直しの段数。
    fn keep(&self, from: usize, to: usize, depth: usize, out: &mut Splice<'_>) {
        if depth > MAX_SWITCH_DEPTH || !may_hold_inert(&self.src[from..to]) {
            out.keep(from, to);
            return;
        }
        let mut kept = from;
        let mut lexer = Lexer::new(&self.src[..to], INERT);
        lexer.seek(from);
        while let Some(lexeme) = lexer.next_lexeme() {
            let Some(tag) = lexer.body(&lexeme) else {
                break;
            };
            let (prefix, local) = tag_qname(tag);
            let opening = !tag.starts_with('/') && !tag.trim_end().ends_with('/');
            let epub = prefix.as_deref() == Some("epub");
            let end = if opening && epub && local == "switch" {
                self.end(SWITCH, lexeme.start, to)
            } else if opening && local == "template" {
                self.end(TEMPLATE, lexeme.start, to)
            } else if epub && local == "trigger" {
                // 対応の無い `epub:trigger` と、自己終了・閉じタグは、タグだけを除く。
                let span = opening
                    .then(|| self.end(TRIGGER, lexeme.start, to))
                    .flatten();
                Some(span.unwrap_or(lexeme.end))
            } else {
                None
            };
            let Some(end) = end else {
                continue;
            };
            out.keep(kept, lexeme.start);
            if epub && local == "switch" {
                if let Some((a, b)) = self.branch(lexeme.start, end) {
                    self.keep(a, b, depth + 1, out);
                }
            }
            lexer.seek(end);
            kept = end;
        }
        out.keep(kept, to);
    }

    /// `from..to` の要素の中身の範囲。開きタグの後ろから、最後の `</` の前まで。
    fn inner(&self, from: usize, to: usize) -> (usize, usize) {
        let markup = &self.src[from..to];
        let Some(gt) = tag_end(markup) else {
            return (to, to);
        };
        let inner = &markup[gt + 1..];
        let len = inner.rfind("</").unwrap_or(inner.len());
        (from + gt + 1, from + gt + 1 + len)
    }

    /// `from..to` の `epub:switch` の、読む枝の中身。最初の、読める名前空間を求める `epub:case`。
    /// 無ければ `epub:default`。
    fn branch(&self, from: usize, to: usize) -> Option<(usize, usize)> {
        let (from, to) = self.inner(from, to);
        let mut default = None;
        let mut lexer = Lexer::new(&self.src[..to], INERT);
        lexer.seek(from);
        while let Some(lexeme) = lexer.next_lexeme() {
            let Some(tag) = lexer.body(&lexeme) else {
                break;
            };
            let (prefix, local) = tag_qname(tag);
            let name = match local.as_str() {
                "case" => CASE,
                "default" => DEFAULT,
                _ => continue,
            };
            if prefix.as_deref() != Some("epub") || tag.starts_with('/') {
                continue;
            }
            let Some(end) = self.end(name, lexeme.start, to) else {
                break;
            };
            if name == DEFAULT {
                default.get_or_insert_with(|| self.inner(lexeme.start, end));
            } else {
                let required = tag_attr(tag, "required-namespace")
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if SUPPORTED_SWITCH_NS.contains(&required.trim()) {
                    return Some(self.inner(lexeme.start, end));
                }
            }
            lexer.seek(end);
        }
        default
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inert_parts_are_removed() {
        for (xhtml, kept) in [
            ("a<!--x-->b<template>c</template>d<epub:trigger/>e", "abde"),
            // 抜いた前後はつながる。
            ("<<!---->br>&am<!---->p;", "<br>&amp;"),
            // 読める名前空間の `case`、無ければ `default`。
            (
                "<epub:switch><epub:case required-namespace=\"x:no\">A</epub:case>\
                 <epub:default>B</epub:default></epub:switch>",
                "B",
            ),
            (
                "<epub:switch><epub:case required-namespace=\"http://www.w3.org/2000/svg\">A\
                 </epub:case><epub:default>B</epub:default></epub:switch>",
                "A",
            ),
            // 閉じていない要素は残し、`epub:trigger` はタグだけを除く。
            ("<template>a<epub:trigger>b", "<template>ab"),
            // 接頭辞の付いた `template` は、後ろの `<template>` の終わりまでを除く。
            ("a<x:template>b<template>c</template>d", "ad"),
            (
                "a<x:template>b</x:template>c",
                "a<x:template>b</x:template>c",
            ),
            // 枝の中で閉じていない `template` は、枝の外の閉じタグとは組まない。
            (
                "<epub:switch><epub:default>D<template>t</epub:default></epub:switch>G</template>H",
                "D<template>tG</template>H",
            ),
        ] {
            assert_eq!(prepare(xhtml), kept, "{xhtml:?}");
        }
    }

    /// `epub:switch` の枝の中の読み直しは `MAX_SWITCH_DEPTH` 段まで。
    #[test]
    fn switches_nested_past_the_limit_are_left() {
        let nested = |depth: usize| {
            format!(
                "{}<template>t</template>{}",
                "<epub:switch><epub:default>".repeat(depth),
                "</epub:default></epub:switch>".repeat(depth)
            )
        };
        assert_eq!(prepare(&nested(MAX_SWITCH_DEPTH)), "");
        assert_eq!(
            prepare(&nested(MAX_SWITCH_DEPTH + 1)),
            "<template>t</template>"
        );
    }

    #[test]
    fn the_kept_prefix_is_borrowed() {
        for (xhtml, borrowed) in [
            ("abc", true),
            ("ab<template>c</template>", true),
            ("<template>c</template>ab", false),
            ("a<!--c-->b", false),
        ] {
            assert_eq!(
                matches!(prepare(xhtml), Cow::Borrowed(_)),
                borrowed,
                "{xhtml:?}"
            );
        }
    }

    /// `epub:template` という要素は EPUB に無いので、ほかの接頭辞の付いた `template` と同じに扱い、
    /// 中身を残す。
    #[test]
    fn epub_template_is_kept_like_any_prefixed_template() {
        for xhtml in [
            "<p><epub:template>abc</epub:template>z</p>",
            "<p><epub:template>a<epub:default>X</epub:default></epub:template>z</p>",
        ] {
            assert_eq!(prepare(xhtml), xhtml);
        }
    }

    /// 除く所の無い章は、下ごしらえで写しを作らない。
    #[test]
    fn chapters_with_nothing_to_remove_are_borrowed() {
        for xhtml in [
            "<html><body><p>本文</p></body></html>",
            // 名前の文字はあるが、除く要素は無い。
            "<p class=\"template switch trigger\">template</p></epub:switch>",
            // `<!--` はあるが、コメントではない。
            "<p title=\"<!--\">a</p><script>if (a<!--b) {}</script><![CDATA[<!-- c -->]]>",
        ] {
            match prepare(xhtml) {
                std::borrow::Cow::Borrowed(s) => assert_eq!(s, xhtml),
                std::borrow::Cow::Owned(s) => panic!("{xhtml:?} was copied into {s:?}"),
            }
        }
        // 末尾だけを除くときも、先頭の部分を借りる。
        assert!(matches!(
            prepare("<p>a</p><!-- c -->"),
            std::borrow::Cow::Borrowed("<p>a</p>")
        ));
    }
}
