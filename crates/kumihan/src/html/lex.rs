//! 章の文字を、`<` で始まる塊とその前の字に区切る字句解析。借りるだけで、ふつうの章では確保しない。
//!
//! 下ごしらえ・要素の木・本文・式の字・CFI の木は、どれもこの 1 つの区切り方で読む。
//!
//! - コメントと、閉じた CDATA の区画は、それぞれ 1 つの塊にする。閉じない CDATA は `<!` のタグと同じ。
//! - 英字・`/`・`!`・`?` の続かない `<` は字。
//! - 要素のタグの終わりは [`TagEnds`]。`!`・`?` で始まる塊は、最初の `>` まで。
//! - `script`・`style` の開きタグの後ろは、閉じタグまで字にする（中の `<` を区切らない）。
//!
//! どの入力でも、時間は長さに比例する。

use std::collections::HashSet;

use super::*;

pub(super) const CDATA_OPEN: &str = "<![CDATA[";
const CDATA_CLOSE: &str = "]]>";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LexemeKind {
    Tag,
    Comment,
    CdataSection,
    /// タグの終わりが無い。ここで区切りは終わる。
    Unterminated,
}

/// `<` で始まる塊 1 つと、その前の字。
pub(crate) struct Lexeme<'a> {
    pub(crate) kind: LexemeKind,
    /// 前の塊の後ろから、この塊の `<` の前までの字。
    pub(crate) text: &'a str,
    /// `<` の位置。
    pub(crate) start: usize,
    /// 塊の後ろの位置（`Unterminated` は文字の終わり）。
    pub(crate) end: usize,
}

#[cfg(test)]
thread_local! {
    /// タグの終わり・引用符・`script` の終わりを探して読んだ字の量（バイト）。
    static SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 読んだ量を数える（テストだけ）。
#[inline]
fn scanned(_bytes: usize) {
    #[cfg(test)]
    SCANNED.with(|c| c.set(c.get() + _bytes));
}

/// この呼び出しまでに読んだ量を返して、0 に戻す（テストだけ）。
#[cfg(test)]
pub(crate) fn take_scanned() -> usize {
    SCANNED.with(|c| c.replace(0))
}

/// 要素のタグの終わりの探し方。
///
/// 属性の `=` の後の引用符の中の `>` は、タグの終わりにしない。引用符の中に `<` があるときは、
/// 閉じる引用符の後ろが属性の区切りになっている場合だけ値にする。値にできない引用符、閉じない引用符、
/// 値の外の `<` に当たったら、最初の `>` で切る（引用符の閉じ忘れで、章の残りが消えないようにする）。
#[derive(Default)]
pub(crate) struct TagEnds {
    /// タグの終わりに届かなかった走査が通った、開きの引用符の位置。ここに来た走査も届かないので、
    /// 同じ所を 2 度読まない。
    failed: HashSet<usize>,
    /// 今の走査が通った、開きの引用符の位置。
    walked: Vec<usize>,
}

impl TagEnds {
    /// `src[start..]` の先頭の `<` で始まる要素のタグの、`>` の後ろの位置。
    pub(crate) fn end(&mut self, src: &str, start: usize) -> Option<usize> {
        self.walked.clear();
        let end = self.quoted_end(src, start);
        if end.is_none() {
            self.failed.extend(self.walked.iter().copied());
        }
        end.or_else(|| {
            let found = src[start..].find('>');
            scanned(found.map_or(src.len() - start, |i| i + 1));
            found.map(|i| start + i + 1)
        })
    }

    /// 引用符で囲んだ値を飛ばして `>` に届けば、その後ろの位置。
    fn quoted_end(&mut self, src: &str, start: usize) -> Option<usize> {
        let bytes = src.as_bytes();
        let mut i = start + 1;
        loop {
            // 値の始まり・タグの終わり・次のタグのどれかまで飛ばす。
            let skip = bytes[i..]
                .iter()
                .position(|b| matches!(b, b'<' | b'>' | b'='));
            scanned(skip.unwrap_or(bytes.len() - i) + 1);
            i += skip?;
            match bytes[i] {
                b'<' => return None,
                b'>' => return Some(i + 1),
                _ => {}
            }
            i += 1;
            while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
                i += 1;
            }
            let Some(&quote @ (b'"' | b'\'')) = bytes.get(i) else {
                continue;
            };
            if self.failed.contains(&i) {
                return None;
            }
            self.walked.push(i);
            let from = i + 1;
            let found = src[from..].find(char::from(quote));
            scanned(found.unwrap_or(src.len() - from));
            let close = from + found?;
            if src[from..close].contains('<') && !ends_value(&bytes[close + 1..]) {
                return None;
            }
            i = close + 1;
        }
    }
}

/// 閉じる引用符の後ろが、属性の区切りになっているか: `>`・`/>`、または空白の後ろに、`>`・`/>` か
/// 次の属性の `名前=`。`名前=` と `>` の前には、値の無い属性の名前（英字・`_`・`:` で始まり、
/// 英数字・`-`・`_`・`:` が続く）が並んでいてもよい。
fn ends_value(rest: &[u8]) -> bool {
    let blanks = |at: usize| {
        rest[at..]
            .iter()
            .take_while(|b| b.is_ascii_whitespace())
            .count()
    };
    let ends_tag = |at: usize| rest[at..].starts_with(b">") || rest[at..].starts_with(b"/>");
    let mut blank = blanks(0);
    let mut at = blank;
    let found = loop {
        if ends_tag(at) {
            break true;
        }
        let name = &rest[at..];
        let len = name
            .iter()
            .take_while(|&&b| !b.is_ascii_whitespace() && !b"=<>/\"'".contains(&b))
            .count();
        if blank == 0 || len == 0 {
            break false;
        }
        // 先頭を限るのは、コメントの終わりの `--` を名前にしないため。
        let valueless = (name[0].is_ascii_alphabetic() || matches!(name[0], b'_' | b':'))
            && name[..len]
                .iter()
                .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':'));
        at += len;
        blank = blanks(at);
        at += blank;
        if rest.get(at) == Some(&b'=') {
            break true;
        }
        if !valueless {
            break false;
        }
    };
    scanned(at);
    found
}

pub(crate) struct Lexer<'a> {
    src: &'a str,
    /// 次の塊の前の字が始まる位置。
    text_from: usize,
    /// 次の `<` を探し始める位置（`script` の中身や字の `<` を飛ばすと、`text_from` より後ろになる）。
    search_from: usize,
    tags: TagEnds,
    /// この位置から始まる CDATA の区画より後ろは、閉じる `]]>` が無い。
    no_cdata_close_from: Option<usize>,
    no_instruction_close_from: Option<usize>,
    /// この位置から始まる処理命令より後ろは、`>` も無い。
    no_instruction_gt_from: Option<usize>,
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(src: &'a str) -> Self {
        Lexer {
            src,
            text_from: 0,
            search_from: 0,
            tags: TagEnds::default(),
            no_cdata_close_from: None,
            no_instruction_close_from: None,
            no_instruction_gt_from: None,
        }
    }

    /// 次の区切りを `pos` から始める。
    pub(crate) fn seek(&mut self, pos: usize) {
        self.text_from = pos;
        self.search_from = pos;
    }

    /// 最後の塊の後ろの字。`next_lexeme` が `None` を返した後に読む。
    pub(crate) fn rest(&self) -> &'a str {
        &self.src[self.text_from..]
    }

    /// タグの塊の、`<` と `>` を除いた中身。ほかの塊には無い。
    pub(crate) fn body(&self, lexeme: &Lexeme<'_>) -> Option<&'a str> {
        (lexeme.kind == LexemeKind::Tag).then(|| &self.src[lexeme.start + 1..lexeme.end - 1])
    }

    /// タグを持たない塊（コメントと CDATA の区画）が字として残すもの。CDATA の区画は中身そのまま
    /// （実体参照を戻さない）で、コメントは空。
    pub(crate) fn literal(&self, lexeme: &Lexeme<'_>) -> Option<&'a str> {
        match lexeme.kind {
            LexemeKind::Comment => Some(""),
            LexemeKind::CdataSection => {
                Some(&self.src[lexeme.start + CDATA_OPEN.len()..lexeme.end - CDATA_CLOSE.len()])
            }
            LexemeKind::Tag | LexemeKind::Unterminated => None,
        }
    }

    /// `at` から始まる、閉じた CDATA の区画の長さ。
    fn cdata_len(&mut self, at: usize) -> Option<usize> {
        let tail = &self.src[at..];
        if self.no_cdata_close_from.is_some_and(|from| at >= from) || !tail.starts_with(CDATA_OPEN)
        {
            return None;
        }
        let close = tail[CDATA_OPEN.len()..].find(CDATA_CLOSE);
        scanned(close.unwrap_or(tail.len()));
        if close.is_none() {
            self.no_cdata_close_from = Some(at);
        }
        close.map(|i| CDATA_OPEN.len() + i + CDATA_CLOSE.len())
    }

    /// `at` から始まる処理命令の長さ。`?>` で終わる。`?>` が後ろに無ければ、HTML の
    /// 注釈と同じく最初の `>` で終わる。
    fn instruction_len(&mut self, at: usize) -> Option<usize> {
        let body = self.src[at..].strip_prefix("<?")?;
        if self.no_instruction_close_from.is_none_or(|from| at < from) {
            let close = body.find("?>");
            scanned(close.unwrap_or(body.len()));
            match close {
                Some(i) => return Some(i + 4),
                None => self.no_instruction_close_from = Some(at),
            }
        }
        if self.no_instruction_gt_from.is_some_and(|from| at >= from) {
            return None;
        }
        let close = body.find('>');
        scanned(close.unwrap_or(body.len()));
        if close.is_none() {
            self.no_instruction_gt_from = Some(at);
        }
        close.map(|i| i + 3)
    }

    /// `from` から始まる `script`・`style` の中身の終わり（閉じタグの `<`）。閉じた CDATA の区画の
    /// 中の閉じタグは数えない。閉じなければ、文字の終わり。
    fn raw_text_end(&mut self, from: usize, name: &str) -> usize {
        let src = self.src;
        let mut at = from;
        while let Some(lt) = src[at..].find('<') {
            at += lt;
            scanned(lt + 1);
            if let Some(len) = self.cdata_len(at) {
                at += len;
            } else if closes_raw_text(&src.as_bytes()[at..], name) {
                return at;
            } else {
                at += 1;
            }
        }
        src.len()
    }

    pub(crate) fn next_lexeme(&mut self) -> Option<Lexeme<'a>> {
        let src = self.src;
        loop {
            let start = self.search_from + src[self.search_from..].find('<')?;
            let tail = &src[start..];
            let (kind, end) = if let Some(len) = html_comment_len(tail) {
                (LexemeKind::Comment, Some(start + len))
            } else if let Some(len) = self.cdata_len(start) {
                (LexemeKind::CdataSection, Some(start + len))
            } else if let Some(len) = self.instruction_len(start) {
                // 要素でも本文でもないので、注釈と同じに扱う。
                (LexemeKind::Comment, Some(start + len))
            } else {
                match tail.as_bytes().get(1) {
                    Some(&c) if c.is_ascii_alphabetic() || c == b'/' => {
                        (LexemeKind::Tag, self.tags.end(src, start))
                    }
                    Some(b'!' | b'?') => {
                        let close = tail.find('>');
                        scanned(close.unwrap_or(tail.len()));
                        (LexemeKind::Tag, close.map(|i| start + i + 1))
                    }
                    _ => {
                        self.search_from = start + 1;
                        continue;
                    }
                }
            };
            let lexeme = Lexeme {
                kind: if end.is_some() {
                    kind
                } else {
                    LexemeKind::Unterminated
                },
                text: &src[self.text_from..start],
                start,
                end: end.unwrap_or(src.len()),
            };
            self.seek(lexeme.end);
            if lexeme.kind == LexemeKind::Tag {
                if let Some(name) = raw_text_element(&src[start + 1..lexeme.end - 1]) {
                    self.search_from = self.raw_text_end(lexeme.end, name);
                }
            }
            return Some(lexeme);
        }
    }
}

/// `tail` が、要素 `name` の閉じタグで始まるか。名前の後ろは、空白・`/`・`>`。
fn closes_raw_text(tail: &[u8], name: &str) -> bool {
    let end = 2 + name.len();
    tail.starts_with(b"</")
        && tail
            .get(2..end)
            .is_some_and(|n| n.eq_ignore_ascii_case(name.as_bytes()))
        && tail
            .get(end)
            .is_some_and(|&b| b.is_ascii_whitespace() || b == b'/' || b == b'>')
}

/// `tag` が、中身を字のまま持つ要素（`script`・`style`）の開きタグなら、その名前。
pub(super) fn raw_text_element(tag: &str) -> Option<&'static str> {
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

    #[test]
    fn an_instruction_ends_at_its_question_mark() {
        use LexemeKind::Comment;
        assert_eq!(
            lexemes("a<?pi x>y?>b"),
            (vec![("a", Comment, "<?pi x>y?>")], "b")
        );
        // `?>` が無ければ、HTML の注釈と同じく最初の `>` まで。
        assert_eq!(lexemes("a<?pi>b"), (vec![("a", Comment, "<?pi>")], "b"));
    }

    /// (塊の前の字、塊の種類、塊) の並びと、後ろに残る字。
    fn lexemes(src: &str) -> (Vec<(&str, LexemeKind, &str)>, &str) {
        let mut lexer = Lexer::new(src);
        let mut out = Vec::new();
        while let Some(lexeme) = lexer.next_lexeme() {
            assert_eq!(
                lexer.body(&lexeme).is_some(),
                lexeme.kind == LexemeKind::Tag
            );
            out.push((lexeme.text, lexeme.kind, &src[lexeme.start..lexeme.end]));
        }
        (out, lexer.rest())
    }

    use LexemeKind::{CdataSection, Comment, Tag, Unterminated};

    #[test]
    fn comments_cdata_and_script_are_single_pieces() {
        let src = "1 < 2<!-- <p> --><![CDATA[<!--]]><script>a<!--</scripts></script><b";
        assert_eq!(
            lexemes(src).0,
            [
                ("1 < 2", Comment, "<!-- <p> -->"),
                ("", CdataSection, "<![CDATA[<!--]]>"),
                ("", Tag, "<script>"),
                ("a<!--</scripts>", Tag, "</script>"),
                ("", Unterminated, "<b"),
            ]
        );
        // CDATA の区画の中の閉じタグは、`script` を閉じない。
        assert_eq!(
            lexemes("<style><![CDATA[</style>]]></style >").0[1],
            ("<![CDATA[</style>]]>", Tag, "</style >")
        );
        // 閉じない CDATA は、最初の `>` まで。
        assert_eq!(
            lexemes("<![CDATA[a>b<![CDATA[c>"),
            (
                vec![("", Tag, "<![CDATA[a>"), ("b", Tag, "<![CDATA[c>")],
                ""
            )
        );
    }

    #[test]
    fn a_less_than_that_starts_no_tag_is_text() {
        for src in ["a<", "a < b", "1<2 <= <漢> < >"] {
            assert_eq!(lexemes(src), (Vec::new(), src));
        }
        assert_eq!(lexemes("a < b</p>c<"), (vec![("a < b", Tag, "</p>")], "c<"));
    }

    #[test]
    fn seeking_back_before_an_unclosed_cdata_still_reads_closed_ones() {
        let mut lexer = Lexer::new("<![CDATA[a>b]]><![CDATA[c>");
        while lexer.next_lexeme().is_some() {}
        lexer.seek(0);
        assert_eq!(lexer.next_lexeme().unwrap().kind, CdataSection);
    }

    /// `src` を終わりまで区切り、読んだ量が長さに比例することを確かめる。
    fn assert_scans_linearly(src: &str, label: &str) {
        SCANNED.with(|c| c.set(0));
        let mut lexer = Lexer::new(src);
        while lexer.next_lexeme().is_some() {}
        let work = SCANNED.with(std::cell::Cell::get);
        assert!(
            work <= 6 * src.len(),
            "{label}: {work} for {} bytes",
            src.len()
        );
    }

    /// 区切りに関わる欠片を、決まった種の乱数で並べた列を繰り返しても、読む量は長さに比例する。
    #[test]
    fn the_amount_scanned_stays_linear_for_random_fragments() {
        const PIECES: &[&str] = &[
            "\"",
            "'",
            "=",
            "<",
            ">",
            " ",
            "/",
            "a",
            "<a ",
            "<![CDATA[",
            "]]>",
            "<script>",
            "</script>",
            "<style ",
            "<!--",
            "-->",
        ];
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = |bound: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % bound as u64) as usize
        };
        for _ in 0..400 {
            let mut unit = String::new();
            for _ in 0..1 + next(10) {
                unit.push_str(PIECES[next(PIECES.len())]);
            }
            let tail = PIECES[next(PIECES.len())];
            for n in [100, 800] {
                let src = unit.repeat(n) + tail;
                assert_scans_linearly(&src, &format!("{unit:?} x{n} {tail:?}"));
            }
        }
    }

    /// 引用符の片方だけや、閉じない区画が並んでも、読む量は章の長さに比例する。
    #[test]
    fn the_amount_scanned_grows_with_the_length_only() {
        for piece in [
            "<a x=\"",
            "<a x='",
            "<a x=\">\" ",
            "<a x=\">\" y='<a ",
            "<a x=\"<\" ",
            "<a x=\">\" x=\"<\" y=",
            "<p t=\">x</p>",
            "<a y='<a x=\"'>\"",
            "<![CDATA[>",
            "<script><![CDATA[",
            "<a x=\"><!--",
            "<?",
            "<? ?",
            "<?a>",
        ] {
            for tail in ["", ">", "\">", "'>"] {
                for n in [500, 2_000] {
                    let src = piece.repeat(n) + tail;
                    assert_scans_linearly(&src, &format!("{piece:?} {tail:?} x{n}"));
                }
            }
        }
    }

    #[test]
    fn a_tag_ends_outside_a_quoted_value() {
        for (src, tag) in [
            ("<p t=\">\">b", "<p t=\">\">"),
            ("<p t = '>' u=1>b", "<p t = '>' u=1>"),
            ("</p t=\">\">b", "</p t=\">\">"),
            // `<` を含む値は、後ろが属性の区切りのとき。
            ("<p t=\"a<b>c\">d", "<p t=\"a<b>c\">"),
            ("<p t=\"<>\"/>d", "<p t=\"<>\"/>"),
            ("<p t=\"<>\" u=\"1\">d", "<p t=\"<>\" u=\"1\">"),
            // 値の無い属性が後ろに続いてもよい。
            ("<p t=\"<>\" hidden>d", "<p t=\"<>\" hidden>"),
            (
                "<p t=\"<>\" data-a b:c _d />e",
                "<p t=\"<>\" data-a b:c _d />",
            ),
            (
                "<p t=\"<>\" hidden u=\"1\">d",
                "<p t=\"<>\" hidden u=\"1\">",
            ),
            // `=` の後でない引用符は数えない。
            ("<p it's>b'>", "<p it's>"),
            // 閉じない引用符と、値にできない引用符は、最初の `>` で切る。
            ("<p t=\">b</p>", "<p t=\">"),
            ("<p t=\">b</p><p u=\"c\">", "<p t=\">"),
            ("<p t=\">b</p><p u=\" c\">", "<p t=\">"),
            ("<p t=\">b</p><p u=\" c d\">", "<p t=\">"),
            ("<p t=\">b</p><a href=\"/c\">", "<p t=\">"),
            ("<p t=\">b\"c\"</p>", "<p t=\">"),
            // `--` は属性の名前ではない。
            ("<p t=\">b<!-- 5\" --> c", "<p t=\">"),
            // `!`・`?` は、引用符を見ない。
            ("<!d \">\">", "<!d \">"),
        ] {
            assert_eq!(lexemes(src).0[0].2, tag, "{src:?}");
        }
    }
}
