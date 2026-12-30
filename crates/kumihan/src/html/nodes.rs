//! 目次・題・言語のような、本文の木を作らない読みが使う、開き・閉じ・字の並び。
//! 区切りは本文の読みと同じ字句解析による。

use std::borrow::Cow;

use super::lex::raw_text_element;
use super::*;

/// 開きタグ。
pub(crate) struct OpenTag<'a> {
    /// 小文字にした名前（接頭辞を含む）。
    pub(crate) name: Cow<'a, str>,
    /// `<` と `>` を除いた中身。属性を読むのに使う。
    pub(crate) tag: &'a str,
    pub(crate) self_closing: bool,
    /// 読んだ字の中の、開きタグの始まりのバイト位置。
    pub(crate) start: usize,
}

impl OpenTag<'_> {
    /// 接頭辞を除いた名前。本文の読みと同じ。
    pub(crate) fn local(&self) -> &str {
        local_of(&self.name)
    }
}

/// 名前の接頭辞（最初の `:` まで）を除いた部分。
pub(crate) fn local_of(name: &str) -> &str {
    name.split_once(':').map_or(name, |(_, local)| local)
}

pub(crate) enum Node<'a> {
    Open(OpenTag<'a>),
    /// 閉じタグの、小文字にした名前。
    Close(Cow<'a, str>),
    /// 実体参照を戻した字か、CDATA の区画の中身そのまま。
    Text(Cow<'a, str>),
}

/// 文書を前から読む。コメント・`<!…>`・`<?…>` と、`script`・`style` の中身は出さない。
/// 閉じないタグがあれば、そこで終わる。
pub(crate) struct Nodes<'a> {
    src: &'a str,
    lexer: Lexer<'a>,
    /// 字の後ろに続けて出す節。
    queued: Option<Node<'a>>,
    /// 次の字は `script`・`style` の中身。
    raw: bool,
    done: bool,
    /// 字の参照の名前のうち、XML の 5 つと `nbsp` のほかを解く。
    names: fn(&str) -> Option<&'static str>,
}

impl<'a> Nodes<'a> {
    pub(crate) fn new(src: &'a str) -> Self {
        Nodes {
            src,
            lexer: Lexer::new(src),
            queued: None,
            raw: false,
            done: false,
            names: |_| None,
        }
    }

    /// 字の参照の名前も `names` で解く。
    pub(crate) fn with_names(mut self, names: fn(&str) -> Option<&'static str>) -> Self {
        self.names = names;
        self
    }

    /// 読んでいる文書。
    pub(crate) fn source(&self) -> &'a str {
        self.src
    }

    /// 次の塊の前の字と、塊が表す節。
    fn step(&mut self) -> (Option<Cow<'a, str>>, Option<Node<'a>>) {
        let raw = std::mem::take(&mut self.raw);
        let names = self.names;
        let text = |s: &'a str| {
            (!raw && !s.is_empty()).then(|| {
                if s.contains('&') {
                    Cow::Owned(decode_entities_with(s, names))
                } else {
                    Cow::Borrowed(s)
                }
            })
        };
        let Some(lexeme) = self.lexer.next_lexeme() else {
            self.done = true;
            return (text(self.lexer.rest()), None);
        };
        let node = match lexeme.kind {
            LexemeKind::Tag => {
                let start = lexeme.start;
                self.lexer
                    .body(&lexeme)
                    .and_then(|tag| self.tag(tag, start))
            }
            LexemeKind::CdataSection => self
                .lexer
                .literal(&lexeme)
                .map(|s| Node::Text(Cow::Borrowed(s))),
            LexemeKind::Comment => None,
            LexemeKind::Unterminated => {
                self.done = true;
                None
            }
        };
        (text(lexeme.text), node)
    }

    fn tag(&mut self, tag: &'a str, start: usize) -> Option<Node<'a>> {
        // たいていの本のタグ名は小文字なので、そのときは写さない。
        let name = qname_slice(tag);
        let name = if name.bytes().any(|b| b.is_ascii_uppercase()) {
            Cow::Owned(name.to_ascii_lowercase())
        } else {
            Cow::Borrowed(name)
        };
        if name.is_empty() {
            return None;
        }
        if tag.starts_with('/') {
            return Some(Node::Close(name));
        }
        self.raw = raw_text_element(tag).is_some();
        Some(Node::Open(OpenTag {
            name,
            tag,
            self_closing: tag.trim_end().ends_with('/'),
            start,
        }))
    }
}

impl<'a> Iterator for Nodes<'a> {
    type Item = Node<'a>;

    fn next(&mut self) -> Option<Node<'a>> {
        loop {
            if let Some(node) = self.queued.take() {
                return Some(node);
            }
            if self.done {
                return None;
            }
            match self.step() {
                (Some(text), node) => {
                    self.queued = node;
                    return Some(Node::Text(text));
                }
                (None, Some(node)) => return Some(node),
                (None, None) => {}
            }
        }
    }
}

/// 要素の中の字を集める。ルビの読み（`rt`・`rp`・`rtc`）は除き、`img` は `alt` を字にする。
#[derive(Default)]
pub(crate) struct Gathered {
    label: String,
    ruby: RubyParts,
    /// 項目の中で開いている要素の名前。
    open: Vec<String>,
    /// 一番外側の `ruby` の、`open` での位置と開きタグの位置。
    ruby_at: Option<(usize, usize)>,
    /// 読んでいる途中の `math` の、組み直した中身と字の並びと入れ子の深さ。
    math: Option<(String, String, usize)>,
    /// 字を集めた後の最初のブロックの境の、`label` の長さ。
    first_block: Option<usize>,
}

impl Gathered {
    /// `ends` は、`node` を読んだ文書のもの。
    pub(crate) fn feed(&mut self, node: &Node<'_>, ends: &RubyEnds<'_>) {
        if self.math.is_some() {
            self.feed_math(node);
            return;
        }
        match node {
            Node::Open(open) if !open.self_closing => self.open_element(open.local(), open.start),
            Node::Close(name) => {
                // 開いた `ruby` の無い所の塊の閉じは、本文の読みと同じく、孤立した `rp`・`rtc` を終える。
                let outside = self.ruby_at.is_none();
                self.close_element(local_of(name));
                if outside && is_ruby_boundary(local_of(name)) {
                    self.ruby = RubyParts::default();
                }
            }
            _ => {}
        }
        if let Node::Open(open) = node {
            self.end_ruby_at_block(open.local(), ends);
        }
        match node {
            Node::Open(open) => match open.local() {
                name @ ("rt" | "rp" | "rtc" | "rb" | "ruby") => {
                    self.ruby.see(name, false, open.self_closing);
                }
                "math" if !open.self_closing && !self.skipping() => {
                    self.math = Some((format!("<{}>", open.tag), String::new(), 1));
                }
                "br" if !self.skipping() => self.label.push(' '),
                "img" if !self.skipping() => {
                    if let Some(alt) = tag_attr(open.tag, "alt") {
                        self.label.push_str(&alt);
                    }
                }
                name if BLOCK_TAGS.contains(&name) => self.block_break(),
                _ => {}
            },
            Node::Close(name) => match local_of(name) {
                "br" if !self.skipping() => self.label.push(' '),
                name @ ("rt" | "rp" | "rtc" | "ruby") => self.ruby.see(name, true, false),
                name if BLOCK_TAGS.contains(&name) => self.block_break(),
                _ => {}
            },
            Node::Text(text) => {
                if !self.skipping() {
                    self.label.push_str(text);
                }
            }
        }
    }

    /// 塊の開きで、本文の読みと同じ条件でルビを終える。
    fn end_ruby_at_block(&mut self, name: &str, ends: &RubyEnds<'_>) {
        if !is_ruby_boundary(name) {
            return;
        }
        let closes = self.ruby_at.is_none_or(|(at, start)| {
            closes_ruby_at_block(name, self.open[..at].iter().map(String::as_str), || {
                ends.has_end(start)
            })
        });
        if closes {
            self.ruby = RubyParts::default();
            self.ruby_at = None;
        }
    }

    fn open_element(&mut self, name: &str, start: usize) {
        if VOID_ELEMENTS.contains(&name) || self.open.len() >= MAX_ELEMENT_DEPTH {
            return;
        }
        if name == "ruby" && self.ruby_at.is_none() {
            self.ruby_at = Some((self.open.len(), start));
        }
        self.open.push(name.to_string());
    }

    /// `ruby` より外側の要素を閉じると、本文と同じく読みも終わる。
    fn close_element(&mut self, name: &str) {
        let Some(at) = self.open.iter().rposition(|open| open == name) else {
            return;
        };
        self.open.truncate(at);
        if let Some((ruby, _)) = self.ruby_at.filter(|&(ruby, _)| at <= ruby) {
            if at < ruby {
                self.ruby = RubyParts::default();
            }
            self.ruby_at = None;
        }
    }

    fn skipping(&self) -> bool {
        self.ruby.rt || self.ruby.hidden()
    }

    /// 最初のブロックの境より後ろの字を捨てる。
    pub(crate) fn cut_at_first_block(&mut self) {
        if let Some(label) = self.first_block {
            self.label.truncate(label);
            self.math = None;
        }
    }

    fn block_break(&mut self) {
        // 読みの中の塊は、本文にも区切りが無い。
        if self.skipping() {
            return;
        }
        if self.first_block.is_none() && !self.label.trim().is_empty() {
            self.first_block = Some(self.label.len());
        }
        self.label.push(' ');
    }

    /// `math` は、本文と同じ字（[`mathml_to_text`]）にする。
    fn feed_math(&mut self, node: &Node<'_>) {
        let Some((markup, plain, depth)) = &mut self.math else {
            return;
        };
        match node {
            Node::Open(open) => {
                markup.push('<');
                markup.push_str(open.tag);
                markup.push('>');
                if open.local() == "math" && !open.self_closing {
                    *depth += 1;
                }
            }
            Node::Close(name) => {
                markup.push_str("</");
                markup.push_str(name);
                markup.push('>');
                if local_of(name) == "math" {
                    *depth -= 1;
                }
                if *depth == 0 {
                    let text = mathml_to_text(markup);
                    self.math = None;
                    self.label.push_str(&text);
                }
            }
            Node::Text(text) => {
                markup.push_str(&text.replace('&', "&amp;").replace('<', "&lt;"));
                plain.push_str(text);
            }
        }
    }

    /// 表示する字。空白の並びは 1 つにまとめる。
    pub(crate) fn label(&self) -> String {
        // 閉じない `math` の中の字は、そのまま足す。
        let open_math = self.math.as_ref().map_or("", |(_, plain, _)| plain);
        self.label
            .split_whitespace()
            .chain(open_math.split_whitespace())
            .collect::<Vec<_>>()
            .join(" ")
    }
}
