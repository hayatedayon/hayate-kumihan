//! 目次・題・言語のような、本文の木を作らない読みが使う、開き・閉じ・字の並び。
//! 区切りは本文の読みと同じ字句解析による。

use std::borrow::Cow;

use super::lex::raw_text_element;
use super::*;

/// 開きタグ。
pub(crate) struct OpenTag<'a> {
    /// 小文字にした名前（接頭辞を含む）。
    pub(crate) name: String,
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
    Close(String),
    /// 実体参照を戻した字か、CDATA の区画の中身そのまま。
    Text(Cow<'a, str>),
}

/// 文書を前から読む。コメント・`<!…>`・`<?…>` と、`script`・`style` の中身は出さない。
/// 閉じないタグがあれば、そこで終わる。
pub(crate) struct Nodes<'a> {
    lexer: Lexer<'a>,
    /// 字の後ろに続けて出す節。
    queued: Option<Node<'a>>,
    /// 次の字は `script`・`style` の中身。
    raw: bool,
    done: bool,
}

impl<'a> Nodes<'a> {
    pub(crate) fn new(src: &'a str) -> Self {
        Nodes {
            lexer: Lexer::new(src),
            queued: None,
            raw: false,
            done: false,
        }
    }

    /// 次の塊の前の字と、塊が表す節。
    fn step(&mut self) -> (Option<Cow<'a, str>>, Option<Node<'a>>) {
        let raw = std::mem::take(&mut self.raw);
        let text = |s: &'a str| {
            (!raw && !s.is_empty()).then(|| {
                if s.contains('&') {
                    Cow::Owned(decode_entities(s))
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
        let name = qname_slice(tag).to_ascii_lowercase();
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
    reading: bool,
    /// 開いている `rp`・`rtc` の数。中は読みで、本文の読みと同じく字にしない。
    extra: usize,
    /// 読んでいる途中の `math` の、組み直した中身と字の並びと入れ子の深さ。
    math: Option<(String, String, usize)>,
    /// 字を集めた後の最初のブロックの境の、`label` の長さ。
    first_block: Option<usize>,
}

impl Gathered {
    pub(crate) fn feed(&mut self, node: &Node<'_>) {
        if self.math.is_some() {
            self.feed_math(node);
            return;
        }
        match node {
            Node::Open(open) => match open.local() {
                "rt" => self.reading = !open.self_closing,
                "rp" | "rtc" if !open.self_closing => self.extra += 1,
                "rb" => self.reading = false,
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
                "rt" => self.reading = false,
                "rp" | "rtc" => self.extra = self.extra.saturating_sub(1),
                // HTML は `rt`・`rp` の閉じタグを省けるので、`ruby` の閉じでも読みを終える。
                "ruby" => {
                    self.reading = false;
                    self.extra = 0;
                }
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

    fn skipping(&self) -> bool {
        self.reading || self.extra > 0
    }

    /// 最初のブロックの境より後ろの字を捨てる。
    pub(crate) fn cut_at_first_block(&mut self) {
        if let Some(label) = self.first_block {
            self.label.truncate(label);
            self.math = None;
        }
    }

    fn block_break(&mut self) {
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
