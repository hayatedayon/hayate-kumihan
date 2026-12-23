//! 章の文字を、`<` で始まる塊とその前の字に区切る字句解析。借りるだけで、確保しない。
//!
//! 本文の読みは、区切り方の違う 3 つの規則を順に通す（`COMMENTS`・`INERT` は下ごしらえ、`BODY` は
//! 要素の木と本文）。規則ごとに違うのは、タグの終わりの探し方と、コメント・CDATA・`script` の扱い。

use super::*;

/// タグの終わりの `>` の探し方。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TagEnd {
    /// 引用符の中の `>` は、タグの終わりにしない。
    Quoted,
    /// 最初の `>`。
    FirstGt,
}

/// `<![CDATA[` の扱い。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Cdata {
    /// 特別に扱わず、ふつうのタグとして区切る。
    AsTag,
    /// `]]>` まで（閉じなければ最後まで）を、中身ごと 1 つの塊にする。
    Section,
}

/// 区切りの規則。
#[derive(Clone, Copy)]
pub(super) struct LexRules {
    pub(super) tag_end: TagEnd,
    pub(super) cdata: Cdata,
    /// コメントを 1 つの塊にし、英字・`/`・`!`・`?` の続かない `<` は字にする。
    pub(super) comments: bool,
    /// `script`・`style` の開きタグの後ろは、閉じタグまで字にする（中の `<` を区切らない）。
    pub(super) raw_script_style: bool,
}

/// コメントを除くときの規則。
pub(super) const COMMENTS: LexRules = LexRules {
    tag_end: TagEnd::Quoted,
    cdata: Cdata::Section,
    comments: true,
    raw_script_style: true,
};

/// 読まない所（`epub:switch`・`template` など）を除くときの規則。どの `<` もタグの始まりにする。
pub(super) const INERT: LexRules = LexRules {
    tag_end: TagEnd::Quoted,
    cdata: Cdata::AsTag,
    comments: false,
    raw_script_style: false,
};

/// 要素の木と本文を読むときの規則。どの `<` もタグの始まりで、最初の `>` で終わる。
pub(super) const BODY: LexRules = LexRules {
    tag_end: TagEnd::FirstGt,
    cdata: Cdata::AsTag,
    comments: false,
    raw_script_style: false,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LexemeKind {
    Tag,
    Comment,
    CdataSection,
    /// タグの終わりが無い。ここで区切りは終わる。
    Unterminated,
}

/// `<` で始まる塊 1 つと、その前の字。
pub(super) struct Lexeme<'a> {
    pub(super) kind: LexemeKind,
    /// 前の塊の後ろから、この塊の `<` の前までの字。
    pub(super) text: &'a str,
    /// `<` の位置。
    pub(super) start: usize,
    /// 塊の後ろの位置（`Unterminated` は文字の終わり）。
    pub(super) end: usize,
}

pub(super) struct Lexer<'a> {
    src: &'a str,
    rules: LexRules,
    /// 次の塊の前の字が始まる位置。
    text_from: usize,
    /// 次の `<` を探し始める位置（`script` の中身を飛ばすと、`text_from` より後ろになる）。
    search_from: usize,
}

impl<'a> Lexer<'a> {
    pub(super) fn new(src: &'a str, rules: LexRules) -> Self {
        Lexer {
            src,
            rules,
            text_from: 0,
            search_from: 0,
        }
    }

    /// 次の区切りを `pos` から始める。
    pub(super) fn seek(&mut self, pos: usize) {
        self.text_from = pos;
        self.search_from = pos;
    }

    /// タグの塊の、`<` と `>` を除いた中身。ほかの塊には無い。
    pub(super) fn body(&self, lexeme: &Lexeme<'_>) -> Option<&'a str> {
        (lexeme.kind == LexemeKind::Tag).then(|| &self.src[lexeme.start + 1..lexeme.end - 1])
    }

    pub(super) fn next_lexeme(&mut self) -> Option<Lexeme<'a>> {
        let src = self.src;
        loop {
            let start = self.search_from + src[self.search_from..].find('<')?;
            let tail = &src[start..];
            let text = &src[self.text_from..start];
            let found = |kind, len: usize| Lexeme {
                kind,
                text,
                start,
                end: start + len,
            };
            let lexeme = if let Some(len) = self
                .rules
                .comments
                .then(|| html_comment_len(tail))
                .flatten()
            {
                found(LexemeKind::Comment, len)
            } else if self.rules.cdata == Cdata::Section && tail.starts_with("<![CDATA[") {
                let len = tail.find("]]>").map_or(tail.len(), |e| e + 3);
                found(LexemeKind::CdataSection, len)
            } else {
                let looks_like_tag = tail[1..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'));
                if self.rules.comments && !looks_like_tag {
                    self.search_from = start + 1;
                    continue;
                }
                let gt = match self.rules.tag_end {
                    TagEnd::Quoted => tag_end(tail),
                    TagEnd::FirstGt => tail.find('>'),
                };
                match gt {
                    Some(gt) => found(LexemeKind::Tag, gt + 1),
                    None => found(LexemeKind::Unterminated, tail.len()),
                }
            };
            self.seek(lexeme.end);
            if self.rules.raw_script_style && lexeme.kind == LexemeKind::Tag {
                if let Some(name) = raw_text_element(&src[start + 1..lexeme.end - 1]) {
                    let rest = &src[lexeme.end..];
                    self.search_from +=
                        find_ascii_ci(rest, &format!("</{name}")).unwrap_or(rest.len());
                }
            }
            return Some(lexeme);
        }
    }
}

/// `tag` が、中身を字のまま持つ要素（`script`・`style`）の開きタグなら、その名前。
fn raw_text_element(tag: &str) -> Option<&'static str> {
    ["script", "style"].into_iter().find(|name| {
        !tag.ends_with('/')
            && tag.len() >= name.len()
            && tag.as_bytes()[..name.len()].eq_ignore_ascii_case(name.as_bytes())
            && tag[name.len()..]
                .chars()
                .next()
                .is_none_or(|c| c.is_ascii_whitespace())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (塊の前の字、塊の種類、塊) の並び。
    fn lexemes(src: &str, rules: LexRules) -> Vec<(&str, &'static str, &str)> {
        let mut lexer = Lexer::new(src, rules);
        let mut out = Vec::new();
        while let Some(lexeme) = lexer.next_lexeme() {
            let kind = match lexeme.kind {
                LexemeKind::Tag => "tag",
                LexemeKind::Comment => "comment",
                LexemeKind::CdataSection => "cdata",
                LexemeKind::Unterminated => "unterminated",
            };
            assert_eq!(
                lexer.body(&lexeme).is_some(),
                lexeme.kind == LexemeKind::Tag
            );
            out.push((lexeme.text, kind, &src[lexeme.start..lexeme.end]));
        }
        out
    }

    #[test]
    fn the_rules_differ_in_where_a_tag_ends() {
        let src = "a<p t=\">\">b";
        assert_eq!(lexemes(src, BODY), [("a", "tag", "<p t=\">")]);
        assert_eq!(lexemes(src, INERT), [("a", "tag", "<p t=\">\">")]);
        assert_eq!(lexemes(src, COMMENTS), [("a", "tag", "<p t=\">\">")]);
    }

    #[test]
    fn only_the_comment_rules_know_comments_cdata_and_script() {
        let src = "1 < 2<!-- <p> --><![CDATA[<!--]]><script>a<!--</script><b";
        assert_eq!(
            lexemes(src, COMMENTS),
            [
                ("1 < 2", "comment", "<!-- <p> -->"),
                ("", "cdata", "<![CDATA[<!--]]>"),
                ("", "tag", "<script>"),
                ("a<!--", "tag", "</script>"),
                ("", "unterminated", "<b"),
            ]
        );
        assert_eq!(
            lexemes("<!--a--><![CDATA[<x>]]>", BODY),
            [("", "tag", "<!--a-->"), ("", "tag", "<![CDATA[<x>"),]
        );
    }

    #[test]
    fn a_lone_less_than_at_the_end_has_no_body() {
        assert_eq!(lexemes("a<", BODY), [("a", "unterminated", "<")]);
        assert_eq!(lexemes("a<", COMMENTS), []);
    }
}
