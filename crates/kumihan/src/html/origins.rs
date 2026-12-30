//! 本文の字が、章のどこから来たか。文字位置を原文の要素と字に結ぶときだけ控える。

use super::{decode_entities, Block, Inline};

/// 控える字の出どころの種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OriginKind {
    /// 章に書かれた字。位置は、その字の始まり。
    Text,
    /// 本文の読みが足した字（改行、セルの区切り、引用符、式の字など）。位置は、足したタグの `<`。
    Added,
    /// 字を持たない要素（画像、SVG、ルビ）。位置は、開きタグの `<`。
    Anchor,
}

/// 行内の中に続けて入る、出どころ 1 つ。`len` は行内の字の数（本文で数えない字も含む）。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Part {
    pub(crate) src: usize,
    pub(crate) len: usize,
    pub(crate) kind: OriginKind,
    /// 字が文字参照を含まない（CDATA の区画の字）。
    pub(crate) literal: bool,
}

impl Part {
    pub(crate) fn added(src: usize, len: usize) -> Self {
        Part {
            src,
            len,
            kind: OriginKind::Added,
            literal: false,
        }
    }

    pub(crate) fn anchor(src: usize) -> Self {
        Part {
            src,
            len: 0,
            kind: OriginKind::Anchor,
            literal: false,
        }
    }
}

/// 本文の字の続き 1 つと、その出どころ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OriginRun {
    pub(crate) plain_start: usize,
    pub(crate) plain_len: usize,
    /// 章の文字列（下ごしらえの前）の中のバイト位置。
    pub(crate) src: usize,
    pub(crate) kind: OriginKind,
    /// この位置を CFI にするときの手がかりに使えるか。本文に数えない塊の字は、長さ 0。
    pub(crate) counted: bool,
}

/// `source` の `from` から、戻した字で `n` 字ぶん進んだ位置。
pub(crate) fn skip_decoded(source: &str, mut from: usize, n: usize, literal: bool) -> usize {
    for _ in 0..n {
        let Some(rest) = source.get(from..) else {
            break;
        };
        let Some(c) = rest.chars().next() else { break };
        let mut width = c.len_utf8();
        if c == '&' && !literal {
            // [`decode_entities`] と同じ幅の中で `;` を探す。戻らない参照は、書いた字のまま。
            let end = rest.bytes().take(34).position(|b| b == b';');
            if let Some(entity) = end.map(|end| &rest[..=end]) {
                if decode_entities(entity) != entity {
                    width = entity.len();
                }
            }
        }
        from += width;
    }
    from
}

struct Piece {
    block: usize,
    inline: usize,
    part: Part,
}

/// 本文の読みが控える出どころ。控えないとき（ふだんの読み）は、何も確保しない。
#[derive(Default)]
pub(crate) struct Origins {
    on: bool,
    pieces: Vec<Piece>,
    /// CDATA の区画で区切れて、次のタグの前の字とつなぐのを待っている出どころ。
    pending: Vec<Part>,
}

impl Origins {
    pub(crate) fn new(on: bool) -> Self {
        Origins {
            on,
            ..Self::default()
        }
    }

    pub(crate) fn is_on(&self) -> bool {
        self.on
    }

    /// `block` 番目の塊の `inline` 番目の行内になる所に、`part` を控える。
    pub(crate) fn push(&mut self, block: usize, inline: usize, part: Part) {
        if self.on {
            self.pieces.push(Piece {
                block,
                inline,
                part,
            });
        }
    }

    /// `parts` を順に控え、空にする。
    pub(crate) fn append(&mut self, block: usize, inline: usize, parts: &mut Vec<Part>) {
        for part in parts.drain(..) {
            self.push(block, inline, part);
        }
    }

    pub(crate) fn wait(&mut self, part: Part) {
        if self.on {
            self.pending.push(part);
        }
    }

    /// 待っていた出どころの後ろに `last` を足して取り出す。
    pub(crate) fn take_waiting(&mut self, last: Vec<Part>) -> Vec<Part> {
        let mut parts = std::mem::take(&mut self.pending);
        parts.extend(last);
        parts
    }

    /// 文字位置が決まった後で、出どころを本文の順の並びにする。本文で数えない字の所で並びを分ける。
    /// `blocks` は本文の塊、`source` は出どころの位置が指す章の文字列。`positions[塊][行内]` はその行内の
    /// 文字位置（末尾の 1 つは塊の終わり）、`content[塊]` はその塊の字を本文に数えるか、`counted[塊]`
    /// は位置の手がかりに使えるか、`end` は章の字数。
    pub(crate) fn finish(
        mut self,
        blocks: &[Block],
        source: &str,
        positions: &[Vec<usize>],
        content: &[bool],
        counted: &[bool],
        end: usize,
    ) -> Vec<OriginRun> {
        // ルビの親の字は、閉じる所で行内になる。中の画像などより後ろの行内なので、行内の順に直す。
        self.pieces.sort_by_key(|p| (p.block, p.inline));
        let mut runs: Vec<OriginRun> = Vec::with_capacity(self.pieces.len());
        let mut previous: Option<(usize, usize, usize)> = None;
        // 今の行内の字ごとの「本文で数える」の印と、そこまで使った字の数。
        let mut flags: Vec<bool> = Vec::new();
        let mut used = 0usize;
        // 出どころのある行内。1 つの出どころの並びが、後ろの行内へ続くことがある（分かれたルビ）。
        let mut holders: Vec<(usize, usize)> =
            self.pieces.iter().map(|p| (p.block, p.inline)).collect();
        holders.dedup();
        let mut holders = holders.into_iter().skip(1);
        for Piece {
            block,
            inline,
            part,
        } in self.pieces
        {
            let counted = counted.get(block).copied().unwrap_or(true);
            let mut start = match previous {
                Some((b, i, next)) if (b, i) == (block, inline) => next,
                _ => {
                    flags.clear();
                    used = 0;
                    let next = holders.next().filter(|next| next.0 == block).map(|n| n.1);
                    let inlines = blocks.get(block).map_or(&[][..], |b| &b.inlines[..]);
                    let to = next.unwrap_or(inlines.len()).min(inlines.len());
                    for inline in inlines.get(inline..to).unwrap_or_default() {
                        match inline {
                            Inline::Text { text, plain, .. }
                            | Inline::Ruby {
                                base: text, plain, ..
                            }
                            | Inline::Math { text, plain, .. } => {
                                flags.extend(plain.counted(text));
                            }
                            Inline::Break { .. } => flags.push(true),
                            _ => break,
                        }
                    }
                    positions
                        .get(block)
                        .and_then(|p| p.get(inline).or_else(|| p.last()))
                        .copied()
                        .unwrap_or(end)
                }
            };
            let run = |plain_start, plain_len, src| OriginRun {
                plain_start,
                plain_len,
                src,
                kind: part.kind,
                counted,
            };
            let is_counted = |i: usize| flags.get(used + i).copied().unwrap_or(true);
            let in_content = content.get(block).copied().unwrap_or(true);
            let mut pushed = false;
            if in_content {
                let (mut i, mut src, mut at) = (0, part.src, 0);
                while i < part.len {
                    if !is_counted(i) {
                        i += 1;
                        continue;
                    }
                    let from = i;
                    while i < part.len && is_counted(i) {
                        i += 1;
                    }
                    if part.kind == OriginKind::Text {
                        src = skip_decoded(source, src, from - at, part.literal);
                        at = from;
                    }
                    // CR と LF の組は区画では改行 1 字で、その位置は CR の所。
                    let crlf = part.kind == OriginKind::Text
                        && source.get(src..).is_some_and(|s| s.starts_with('\n'))
                        && source.get(..src).is_some_and(|s| s.ends_with('\r'));
                    runs.push(run(start, i - from, src - usize::from(crlf)));
                    start += i - from;
                    pushed = true;
                }
            }
            if !pushed {
                runs.push(run(start, 0, part.src));
            }
            used += part.len;
            previous = Some((block, inline, start));
        }
        runs
    }
}
