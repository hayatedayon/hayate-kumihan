//! CFI の段を数えるための木。下ごしらえの前の章を本文と同じ字句の読み方で 1 度読み、要素の親と順、
//! `id`、要素の間の字の区画だけを持つ。本文にする字は決めない。

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

use super::*;

/// 木にする深さの上限。超えた分は、親の子として平らに並べる。
pub(crate) const MAX_COUNT_DEPTH: usize = 256;
/// 読む塊の数の上限。超えた残りは、1 つの字として扱う。
const MAX_NODES: usize = 1_000_000;
/// `id` を探す属性の数の上限。
const MAX_ID_SEARCH: usize = 128;
/// `id` の長さの上限（バイト）。
const MAX_ID_BYTES: usize = 8192;

/// 根より前にある要素と区画の段は、この値から下へ振る。文書の順に大きくなる。
const BEFORE_ROOT_ELEMENT: usize = 1_000_000;
/// 段の値がこれ以上なら、根より前の物。
pub(crate) const BEFORE_ROOT_FLOOR: usize = 900_000;

/// 根に選ばない要素。`html` の無い章で、本文より前に書かれる物。
const NOT_ROOT: &[&str] = &["head", "meta", "link", "style", "title", "script"];

/// [`CountTree::chars_before`] が数え終えた所。
#[derive(Debug, Default)]
pub(crate) struct CharCursor {
    mark: usize,
    src: usize,
    chars: usize,
}

#[cfg(test)]
thread_local! {
    static READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn count_read(bytes: usize) {
    READ.with(|r| r.set(r.get() + bytes));
}

/// 字の位置を数えるために読み直したバイト数を返して、0 に戻す。
#[cfg(test)]
pub(crate) fn take_read() -> usize {
    READ.with(|r| r.replace(0))
}

/// 親の無い要素、閉じタグの無い要素の目印。
const NONE: u32 = u32::MAX;

/// 章の中の位置と番号を `u32` にする。章の大きさは、呼ぶ側が [`MAX_COUNT_BYTES`] までにする。
fn narrow(n: usize) -> u32 {
    n as u32
}

/// 木と対応を作る章の大きさの上限（バイト）。位置と番号を `u32` で持てる大きさ。
pub(crate) const MAX_COUNT_BYTES: usize = (u32::MAX / 8) as usize;

#[derive(Debug, Clone, Copy)]
enum Child {
    Element(u32),
    Chunk(u32),
}

#[derive(Debug)]
pub(crate) struct CountElement {
    /// 同じ名前は 1 つの確保を指す。
    pub(crate) name: Tag,
    id: Option<Box<str>>,
    /// 親の要素。根と文書は [`NONE`]。
    parent: u32,
    /// 親の中の段の値。
    step: u32,
    /// 開きタグの `<` の位置。
    open: u32,
    /// 閉じタグの `<` の位置。閉じタグが無ければ [`NONE`]。
    close: u32,
    /// 文書の順の番号と、この要素の中の物の次の番号。
    order: u32,
    end_order: u32,
    depth: u32,
    children: Vec<Child>,
}

impl Default for CountElement {
    fn default() -> Self {
        Self {
            name: Tag::default(),
            id: None,
            parent: NONE,
            step: 0,
            open: 0,
            close: NONE,
            order: 0,
            end_order: 0,
            depth: 0,
            children: Vec::new(),
        }
    }
}

impl CountElement {
    pub(crate) fn parent(&self) -> Option<usize> {
        (self.parent != NONE).then_some(self.parent as usize)
    }

    /// 親の中の段の値。
    pub(crate) fn step(&self) -> usize {
        self.step as usize
    }

    /// 開きタグの `<` の位置。
    #[cfg(test)]
    pub(crate) fn open(&self) -> usize {
        self.open as usize
    }

    /// 閉じタグの `<` の位置。
    pub(crate) fn close(&self) -> Option<usize> {
        (self.close != NONE).then_some(self.close as usize)
    }
}

/// 要素の間の字の区画。
#[derive(Debug)]
pub(crate) struct Chunk {
    parent: u32,
    step: u32,
    /// 章の文字列の中の、区画の字がある範囲。
    start: u32,
    end: u32,
    /// [`CountTree`] の `decoded` のうち、実体参照を戻したこの区画の字の範囲。章の `start..end` が
    /// そのまま字なら持たない（`text_from` が [`NONE`]）。
    text_from: u32,
    text_to: u32,
    /// [`CountTree`] の `marks` のうち、この区画の分の範囲。塊が 1 つで CDATA でなければ空。
    marks_from: u32,
    marks_to: u32,
    /// 区画の字のうち、本文で数える字の数。
    count: u32,
    /// 文書の順の番号。
    order: u32,
}

impl Chunk {
    pub(crate) fn parent(&self) -> usize {
        self.parent as usize
    }

    pub(crate) fn step(&self) -> usize {
        self.step as usize
    }
}

/// 区画に足した塊 1 つの (始まる位置, それより前の本文で数える字の数, CDATA の中身か)。
type Mark = (u32, u32, bool);

/// 段の列が指す物。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CountNode {
    Element(usize),
    Chunk(usize),
    /// 字の無い区画。隣の要素か親の頭にあるものとして指せる。
    Gap,
    /// 木に無い。
    Missing,
}

/// 段の列をたどった結果。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Walked {
    pub(crate) node: CountNode,
    /// 文書の順の位置。[`CountTree::element_order`] などと比べる。
    pub(crate) order: CountOrder,
    /// 段の `id` が番号の指す要素と違い、その `id` の要素へ移ってたどった。
    pub(crate) moved_by_id: bool,
    /// 段の `id` が番号の指す要素と違い、その `id` の要素からも続けられなかった。
    pub(crate) id_failed: bool,
    /// 段の `id` が合っている要素のうち、いちばん深いもの。
    pub(crate) id_element: Option<usize>,
}

/// 文書の順の位置。番号と、同じ番号の中の順。
pub(crate) type CountOrder = (u32, u32);

/// 番号 `rank` の物そのものの位置。
fn at_node(rank: u32) -> CountOrder {
    (rank, u32::MAX)
}

/// 番号 `rank` の物のすぐ手前の、深さ `depth` の要素の中の字の無い所の位置。深い要素の末尾は、
/// 浅い要素の末尾より前にある。
fn before_node(rank: u32, depth: u32) -> CountOrder {
    (rank, u32::MAX - 1 - depth)
}

/// 根の子の段を、文書の順に並べる値。根より前の物は大きい段を持つ。
fn step_key(step: usize) -> (u8, usize) {
    if (BEFORE_ROOT_FLOOR..=BEFORE_ROOT_FLOOR * 2).contains(&step) {
        (0, step)
    } else {
        (1, step)
    }
}

/// `vec` が持っているヒープ（バイト）。中身がさらに持つ分は含まない。
pub(crate) fn heap_of<T>(vec: &Vec<T>) -> usize {
    vec.capacity() * size_of::<T>()
}

impl CountTree {
    /// 持っているヒープの見積もり（バイト）。要素の名前は数十種類を共有するので数えない。`id` の表は
    /// 後から作られることがあるので、`id` のある要素は、表の 1 項目と字の写しも数える。
    ///
    /// 欄を全部並べて取り出し、欄を足したらここがコンパイルで落ちるようにする。
    pub(crate) fn heap_bytes(&self) -> usize {
        let Self {
            elements,
            chunks,
            marks,
            decoded,
            root: _,
            flattened: _,
            ids: _,
        } = self;
        let in_elements: usize = elements
            .iter()
            .map(|element| {
                let CountElement {
                    name: _,
                    id,
                    parent: _,
                    step: _,
                    open: _,
                    close: _,
                    order: _,
                    end_order: _,
                    depth: _,
                    children,
                } = element;
                let in_table = size_of::<(Box<str>, Option<u32>)>();
                id.as_ref().map_or(0, |id| 2 * id.len() + in_table) + heap_of(children)
            })
            .sum();
        heap_of(elements) + heap_of(chunks) + heap_of(marks) + decoded.capacity() + in_elements
    }
}

#[derive(Debug)]
pub(crate) struct CountTree {
    /// 0 番目は文書。
    pub(crate) elements: Vec<CountElement>,
    /// 始まる位置の順に並ぶ。
    pub(crate) chunks: Vec<Chunk>,
    /// 全部の区画の塊。区画ごとに続けて並ぶ。
    marks: Vec<Mark>,
    /// そのままでは字にならない区画の、字。区画ごとに続けて並ぶ。
    decoded: String,
    pub(crate) root: usize,
    /// 深さの上限を超えて、平らに並べた要素がある。
    pub(crate) flattened: bool,
    /// `id` ごとの要素。2 つ以上ある `id` は `None`。食い違う段をたどるときに 1 度だけ作る。
    ids: OnceLock<HashMap<Box<str>, Option<u32>>>,
}

/// XML の読み手と同じく、書かれた `\r\n` と単独の `\r` を `\n` 1 つにする（XML 1.0 の 2.11）。
/// 文字参照の `&#13;` は戻す前なので残る。
fn line_ends(written: &str) -> Cow<'_, str> {
    if written.contains('\r') {
        Cow::Owned(written.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(written)
    }
}

struct Builder<'a> {
    xhtml: &'a str,
    names: Interner,
    elements: Vec<CountElement>,
    chunks: Vec<Chunk>,
    marks: Vec<Mark>,
    decoded: String,
}

impl Builder<'_> {
    /// 章の `start..end` に書かれた塊 `written` を、実体参照と行末を戻して足す。`literal` は CDATA の
    /// 中身で、実体参照は戻さない。
    fn add_text(&mut self, parent: usize, start: usize, end: usize, written: &str, literal: bool) {
        // 章の範囲がそのまま字になる塊は、字を作らない。
        let verbatim = !literal && !written.contains(['&', '\r']);
        let decoded;
        let text: &str = if verbatim {
            written
        } else if literal {
            decoded = line_ends(written).into_owned();
            &decoded
        } else {
            decoded = decode_entities(&line_ends(written));
            &decoded
        };
        if text.is_empty() {
            return;
        }
        let count = narrow(text.chars().count());
        let mark = narrow(self.marks.len());
        if let Some(&Child::Chunk(last)) = self.elements[parent].children.last() {
            let chunk = &mut self.chunks[last as usize];
            // 親の最後の子が区画なら、その区画はいちばん後に足した物で、字と塊は末尾にある。
            if chunk.marks_from == chunk.marks_to {
                chunk.marks_from = mark;
                chunk.marks_to = mark + 1;
                self.marks.push((chunk.start, 0, false));
            }
            debug_assert_eq!(chunk.marks_to as usize, self.marks.len());
            if chunk.text_from == NONE {
                chunk.text_from = narrow(self.decoded.len());
                self.decoded
                    .push_str(&self.xhtml[chunk.start as usize..chunk.end as usize]);
            } else {
                debug_assert_eq!(chunk.text_to as usize, self.decoded.len());
            }
            self.decoded.push_str(text);
            chunk.text_to = narrow(self.decoded.len());
            chunk.end = narrow(end);
            self.marks.push((narrow(start), chunk.count, literal));
            chunk.marks_to += 1;
            chunk.count += count;
            return;
        }
        let chunk = narrow(self.chunks.len());
        let marks_to = if literal {
            self.marks.push((narrow(start), 0, true));
            mark + 1
        } else {
            mark
        };
        let (mut text_from, mut text_to) = (NONE, NONE);
        if !verbatim {
            text_from = narrow(self.decoded.len());
            self.decoded.push_str(text);
            text_to = narrow(self.decoded.len());
        }
        self.chunks.push(Chunk {
            parent: narrow(parent),
            step: 0,
            start: narrow(start),
            end: narrow(end),
            text_from,
            text_to,
            marks_from: mark,
            marks_to,
            count,
            order: 0,
        });
        self.elements[parent].children.push(Child::Chunk(chunk));
    }

    fn attach(&mut self, parent: usize, element: usize) {
        self.elements[parent]
            .children
            .push(Child::Element(narrow(element)));
    }
}

impl CountTree {
    pub(crate) fn build(xhtml: &str) -> Self {
        let mut tree = Builder {
            xhtml,
            names: Interner::default(),
            elements: vec![CountElement::default()],
            chunks: Vec::new(),
            marks: Vec::new(),
            decoded: String::new(),
        };
        let mut stack: Vec<usize> = vec![0];
        let mut lexer = Lexer::new(xhtml);
        // 読み切らずに止めたときに、字として足す残り。
        let mut unread = None;
        let mut node_count = 0usize;
        let mut flattened = false;
        while let Some(lexeme) = lexer.next_lexeme() {
            node_count += 1;
            if node_count > MAX_NODES {
                unread = Some(lexeme.start - lexeme.text.len());
                break;
            }
            let top = stack[stack.len() - 1];
            tree.add_text(
                top,
                lexeme.start - lexeme.text.len(),
                lexeme.start,
                lexeme.text,
                false,
            );
            if let Some(literal) = lexer.literal(&lexeme) {
                tree.add_text(top, lexeme.start, lexeme.end, literal, true);
                continue;
            }
            let Some(tag) = lexer.body(&lexeme) else {
                unread = Some(lexeme.start);
                break;
            };
            let trimmed = tag.trim();
            if trimmed.starts_with('!') || trimmed.starts_with('?') {
                continue;
            }
            let closing = trimmed.starts_with('/');
            let self_closing = trimmed.ends_with('/');
            let written: String = trimmed
                .trim_start_matches('/')
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
                .collect::<String>()
                .to_ascii_lowercase();
            let name = written.rsplit(':').next().unwrap_or("").to_string();
            if name.is_empty() {
                continue;
            }
            if closing {
                let found = stack.iter().rposition(|&e| *tree.elements[e].name == *name);
                if let Some(pos) = found.filter(|&pos| pos > 0) {
                    // 閉じない要素は、閉じタグの来た要素の子にする。
                    let matched = stack[pos];
                    for element in stack.drain(pos + 1..) {
                        tree.attach(matched, element);
                    }
                    stack.truncate(pos);
                    tree.elements[matched].close = narrow(lexeme.start);
                    tree.attach(stack[pos - 1], matched);
                }
                continue;
            }
            // `id` を探すのは、先頭の属性だけ。
            let id_attribute = attributes(tag)
                .take(MAX_ID_SEARCH)
                .find(|a| a.name.eq_ignore_ascii_case("id"));
            let id = id_attribute.map(|a| {
                let mut id = attr_value(a.value).into_owned();
                crate::book::truncate_to_char_boundary(&mut id, MAX_ID_BYTES);
                id.into_boxed_str()
            });
            let element = tree.elements.len();
            // 名前だけで空要素とみなすのは HTML の要素だけ。接頭辞つきの名前と、`svg`・`math` の中の
            // 同じ名前（SVG の `image` は子を持てる）は、書かれた開きと閉じのとおりに数える。
            let void = self_closing
                || (VOID_ELEMENTS.contains(&name.as_str())
                    && written == name
                    && !stack
                        .iter()
                        .any(|&e| matches!(&*tree.elements[e].name, "svg" | "math")));
            let name = tree.names.tag(&name);
            tree.elements.push(CountElement {
                name,
                id,
                open: narrow(lexeme.start),
                ..CountElement::default()
            });
            let top = stack[stack.len() - 1];
            if void {
                tree.attach(top, element);
            } else if stack.len() <= MAX_COUNT_DEPTH {
                stack.push(element);
            } else {
                flattened = true;
                tree.attach(top, element);
            }
        }
        let rest_from = unread.unwrap_or(xhtml.len() - lexer.rest().len());
        if let Some(&top) = stack.last() {
            tree.add_text(top, rest_from, xhtml.len(), &xhtml[rest_from..], false);
        }
        while stack.len() > 1 {
            if let Some(element) = stack.pop() {
                tree.attach(stack[stack.len() - 1], element);
            }
        }
        let Builder {
            xhtml: _,
            names: _,
            mut elements,
            mut chunks,
            mut marks,
            mut decoded,
        } = tree;
        let root = choose_root(&elements);
        number(&mut elements, &mut chunks, root);
        order(&mut elements, &mut chunks, root);
        // 覚えに持つことがあるので、伸ばしながら作った余りを返す。
        for element in &mut elements {
            element.children.shrink_to_fit();
        }
        marks.shrink_to_fit();
        decoded.shrink_to_fit();
        elements.shrink_to_fit();
        chunks.shrink_to_fit();
        CountTree {
            elements,
            chunks,
            marks,
            decoded,
            root,
            flattened,
            ids: OnceLock::new(),
        }
    }

    /// `src` の位置の字を持つ区画。
    pub(crate) fn chunk_at(&self, src: usize) -> Option<usize> {
        let after = self.chunks.partition_point(|c| c.start as usize <= src);
        let index = after.checked_sub(1)?;
        (src < self.chunks[index].end as usize).then_some(index)
    }

    /// 区画 `chunk` の、実体参照を戻した字。`xhtml` は木を作った章。
    pub(crate) fn chunk_text<'a>(&'a self, chunk: usize, xhtml: &'a str) -> &'a str {
        let chunk = &self.chunks[chunk];
        if chunk.text_from == NONE {
            &xhtml[chunk.start as usize..chunk.end as usize]
        } else {
            &self.decoded[chunk.text_from as usize..chunk.text_to as usize]
        }
    }

    /// 区画 `chunk` の字のうち、章の位置 `src` より前にある、本文で数える字の数。`xhtml` は木を作った章。
    ///
    /// 同じ塊の中を続けて尋ねるときは、`cursor` の位置から先だけを数える。
    pub(crate) fn chars_before(
        &self,
        chunk: usize,
        src: usize,
        xhtml: &str,
        cursor: &mut CharCursor,
    ) -> usize {
        let chunk = &self.chunks[chunk];
        let marks = &self.marks[chunk.marks_from as usize..chunk.marks_to as usize];
        let only = [(chunk.start, 0, false)];
        let marks = if marks.is_empty() { &only } else { marks };
        let after = marks.partition_point(|m| m.0 as usize <= src);
        let Some(&(start, before, literal)) = after.checked_sub(1).and_then(|i| marks.get(i))
        else {
            return 0;
        };
        let (start, before) = (start as usize, before as usize);
        // CDATA の区画の中身は、区画の頭の印の後ろから数える。
        let from = match literal {
            true => start + super::lex::CDATA_OPEN.len(),
            false => start,
        };
        // 除いた所をまたいで分けた出どころは、塊の途中を指す。
        if cursor.mark != start || cursor.src > src || cursor.src < from {
            *cursor = CharCursor {
                mark: start,
                src: from,
                chars: before,
            };
        }
        let added = xhtml.get(cursor.src..src).map_or(0, |s| {
            #[cfg(test)]
            count_read(s.len());
            let s_lines = line_ends(s);
            // 前に数えた CR と組の LF は、もう数えてある。
            let halved = s.starts_with('\n')
                && cursor.src > from
                && xhtml.as_bytes()[cursor.src - 1] == b'\r';
            let count = match literal {
                true => s_lines.chars().count(),
                false => decode_entities(&s_lines).chars().count(),
            };
            count - usize::from(halved)
        });
        cursor.src = src;
        cursor.chars += added;
        cursor.chars
    }

    /// 開きタグが `src` から始まる要素。要素の番号は、開きタグの順。
    pub(crate) fn opened_at(&self, src: usize) -> Option<usize> {
        let src = u32::try_from(src).ok()?;
        let index = self.elements[1..]
            .binary_search_by_key(&src, |e| e.open)
            .ok()?;
        Some(index + 1)
    }

    /// 根からの段の列をたどる。`steps` は段の値と、段に書かれた `id`。
    ///
    /// 偶数の段は子の要素、奇数の段は最後にだけ置ける字の区画。番号の指す要素の `id` が書かれた
    /// `id` と違うか、要素が無いときは、章の中にその `id` の要素がちょうど 1 つあれば、そこから続ける。
    pub(crate) fn walk(&self, steps: &[(usize, Option<&str>)]) -> Walked {
        let mut at = self.root;
        let mut moved_by_id = false;
        let mut id_failed = false;
        let mut id_element = None;
        for (i, &(step, id)) in steps.iter().enumerate() {
            let children = &self.elements[at].children;
            let element = |wanted: usize| {
                children.iter().find_map(|child| match *child {
                    Child::Element(e) if self.elements[e as usize].step() == wanted => {
                        Some(e as usize)
                    }
                    _ => None,
                })
            };
            let last = i + 1 == steps.len();
            if step % 2 == 0 {
                let mut next = element(step);
                if let Some(id) = id {
                    if next.is_none_or(|e| self.elements[e].id.as_deref() != Some(id)) {
                        if let Some(&Some(found)) = self.ids().get(id) {
                            next = Some(found as usize);
                            moved_by_id = true;
                        } else {
                            id_failed = true;
                        }
                    }
                }
                if let Some(next) = next {
                    if id.is_some() && self.elements[next].id.as_deref() == id {
                        id_element = Some(next);
                    }
                    at = next;
                    continue;
                }
            } else if last {
                let chunk = children.iter().find_map(|child| match *child {
                    Child::Chunk(c) if self.chunks[c as usize].step() == step => Some(c as usize),
                    _ => None,
                });
                if let Some(chunk) = chunk {
                    return Walked {
                        node: CountNode::Chunk(chunk),
                        order: self.chunk_order(chunk),
                        moved_by_id,
                        id_failed,
                        id_element,
                    };
                }
                if step == 1 || element(step - 1).is_some() || element(step + 1).is_some() {
                    return Walked {
                        node: CountNode::Gap,
                        order: self.gap_order(at, step),
                        moved_by_id,
                        id_failed,
                        id_element,
                    };
                }
            }
            return Walked {
                node: CountNode::Missing,
                order: self.gap_order(at, step),
                moved_by_id,
                id_failed,
                id_element,
            };
        }
        Walked {
            node: CountNode::Element(at),
            order: self.element_order(at),
            moved_by_id,
            id_failed,
            id_element,
        }
    }

    fn ids(&self) -> &HashMap<Box<str>, Option<u32>> {
        self.ids.get_or_init(|| {
            let mut ids = HashMap::new();
            for (element, e) in self.elements.iter().enumerate() {
                if let Some(id) = &e.id {
                    ids.entry(id.clone())
                        .and_modify(|found| *found = None)
                        .or_insert(Some(narrow(element)));
                }
            }
            ids
        })
    }

    /// 要素の子のうち、最後の要素の段の値。要素の子が無ければ 0。
    pub(crate) fn last_element_step(&self, element: usize) -> usize {
        self.elements[element]
            .children
            .iter()
            .rev()
            .find_map(|child| match *child {
                Child::Element(e) => Some(self.elements[e as usize].step()),
                Child::Chunk(_) => None,
            })
            .unwrap_or(0)
    }

    /// 要素の文書の順の位置。
    pub(crate) fn element_order(&self, element: usize) -> CountOrder {
        at_node(self.elements[element].order)
    }

    /// 要素の中の物の位置は、すべてこの値より小さいか等しい。
    pub(crate) fn element_end_order(&self, element: usize) -> CountOrder {
        before_node(
            self.elements[element].end_order,
            self.elements[element].depth,
        )
    }

    pub(crate) fn chunk_order(&self, chunk: usize) -> CountOrder {
        at_node(self.chunks[chunk].order)
    }

    /// `parent` の子の段 `step` に当たる、字の無い所の位置。
    pub(crate) fn gap_order(&self, parent: usize, step: usize) -> CountOrder {
        let wanted = step_key(step);
        let next = self.elements[parent]
            .children
            .iter()
            .map(|child| match *child {
                Child::Element(e) => {
                    let element = &self.elements[e as usize];
                    (step_key(element.step()), element.order)
                }
                Child::Chunk(c) => {
                    let chunk = &self.chunks[c as usize];
                    (step_key(chunk.step()), chunk.order)
                }
            })
            .filter(|&(key, _)| key >= wanted)
            .min();
        match next {
            Some((key, order)) if key == wanted => at_node(order),
            Some((_, order)) => before_node(order, self.elements[parent].depth),
            None => self.element_end_order(parent),
        }
    }

    /// 根からの道。段の値と `id`。根そのものは空。
    pub(crate) fn path(&self, element: usize) -> Vec<(usize, Option<&str>)> {
        let mut path = Vec::new();
        let mut at = element;
        while at != self.root {
            let Some(parent) = self.elements[at].parent() else {
                break;
            };
            path.push((self.elements[at].step(), self.elements[at].id.as_deref()));
            at = parent;
        }
        path.reverse();
        path
    }
}

/// 根の要素。`html`、無ければ本文より前に書かれる物でない最初の要素、それも無ければ最初の要素。
fn choose_root(elements: &[CountElement]) -> usize {
    let top = || {
        elements[0].children.iter().filter_map(|c| match c {
            Child::Element(e) => Some(*e as usize),
            Child::Chunk(_) => None,
        })
    };
    top()
        .find(|&e| &*elements[e].name == "html")
        .or_else(|| top().find(|&e| !NOT_ROOT.contains(&&*elements[e].name)))
        .or_else(|| top().next())
        .unwrap_or(0)
}

/// 根の下の要素と区画に、文書の順の番号を振る。
fn order(elements: &mut [CountElement], chunks: &mut [Chunk], root: usize) {
    let sorted = |elements: &[CountElement], chunks: &[Chunk], parent: usize| {
        let mut children = elements[parent].children.clone();
        children.sort_by_key(|child| match *child {
            Child::Element(e) => step_key(elements[e as usize].step()),
            Child::Chunk(c) => step_key(chunks[c as usize].step()),
        });
        children
    };
    let mut rank = 1u32;
    let mut open = vec![(root, sorted(elements, chunks, root).into_iter())];
    elements[root].order = 0;
    while let Some((parent, children)) = open.last_mut() {
        let parent = *parent;
        match children.next() {
            Some(Child::Element(e)) => {
                let e = e as usize;
                elements[e].order = rank;
                elements[e].depth = elements[parent].depth + 1;
                rank += 1;
                open.push((e, sorted(elements, chunks, e).into_iter()));
            }
            Some(Child::Chunk(c)) => {
                chunks[c as usize].order = rank;
                rank += 1;
            }
            None => {
                elements[parent].end_order = rank;
                open.pop();
            }
        }
    }
}

/// 親と段の値を振る。根の外にある要素と区画は、根の子として指せるようにする。
/// 根の中の段は、外に何があっても変わらない。
fn number(elements: &mut [CountElement], chunks: &mut [Chunk], root: usize) {
    for parent in 0..elements.len() {
        let children = std::mem::take(&mut elements[parent].children);
        let mut seen = 0;
        for &child in &children {
            match child {
                Child::Element(e) => {
                    seen += 1;
                    elements[e as usize].parent = narrow(parent);
                    elements[e as usize].step = seen * 2;
                }
                Child::Chunk(c) => chunks[c as usize].step = seen * 2 + 1,
            }
        }
        elements[parent].children = children;
    }
    if root == 0 {
        return;
    }
    let outer = std::mem::take(&mut elements[0].children);
    let Some(at) = outer
        .iter()
        .position(|c| matches!(c, Child::Element(e) if *e as usize == root))
    else {
        return;
    };
    let is_element = |c: &&Child| matches!(c, Child::Element(_));
    // 根より後ろの要素の段は、根の中の要素の数の次から数える。
    let inner = narrow(elements[root].children.iter().filter(is_element).count());
    let before_root = narrow(BEFORE_ROOT_ELEMENT);
    // 根より前の物。根に近いほど大きい段にする。
    let mut back = 0;
    for &child in outer[..at].iter().rev() {
        match child {
            Child::Element(e) => {
                back += 1;
                elements[e as usize].parent = narrow(root);
                elements[e as usize].step = before_root.saturating_sub(back * 2);
            }
            Child::Chunk(c) => {
                chunks[c as usize].parent = narrow(root);
                chunks[c as usize].step = before_root.saturating_sub(back * 2 + 1);
            }
        }
        // 道の有無は根の子から調べるので、根の外の物も子に入れる。
        elements[root].children.push(child);
    }
    // 根より後ろの物。根の末尾の区画の段を空けて、その後ろに続ける。
    let mut seen = inner + 1;
    for &child in &outer[at + 1..] {
        match child {
            Child::Element(e) => {
                seen += 1;
                elements[e as usize].parent = narrow(root);
                elements[e as usize].step = seen * 2;
            }
            Child::Chunk(c) => {
                chunks[c as usize].parent = narrow(root);
                chunks[c as usize].step = seen * 2 + 1;
            }
        }
        elements[root].children.push(child);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps_to(xhtml: &str, name: &str) -> Vec<usize> {
        let tree = CountTree::build(xhtml);
        let element = tree
            .elements
            .iter()
            .position(|e| &*e.name == name)
            .expect(name);
        tree.path(element)
            .into_iter()
            .map(|(step, _)| step)
            .collect()
    }

    /// 子を持てる要素は、HTML の空要素と同じ名前でも、書かれたとおりに段を数える。
    #[test]
    fn elements_that_only_share_a_name_with_a_void_one_keep_their_children() {
        let page = |body: &str| format!("<html><head></head><body>{body}<p>後</p></body></html>");
        let svg = page("<svg><image href=\"a.png\"><title>t</title></image><g/></svg>");
        assert_eq!(steps_to(&svg, "g"), [4, 2, 4]);
        assert_eq!(steps_to(&svg, "p"), [4, 4]);
        for first in [
            "<m:source><m:part>t</m:part></m:source>",
            "<x:col><x:part>t</x:part></x:col>",
        ] {
            assert_eq!(steps_to(&page(first), "p"), [4, 4], "{first}");
        }
        // HTML の空要素は、閉じが無くても子を持たない。
        assert_eq!(steps_to(&page("<div><br><b>x</b></div>"), "b"), [4, 2, 4]);
    }
}
