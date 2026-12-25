//! 本文の字が、章のどこから来たか。文字位置を原文の要素と字に結ぶときだけ控える。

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

/// 行内の中に続けて入る、出どころ 1 つ。`len` は本文で数える字の数。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Part {
    pub(crate) src: usize,
    pub(crate) len: usize,
    pub(crate) kind: OriginKind,
}

impl Part {
    pub(crate) fn added(src: usize, len: usize) -> Self {
        Part {
            src,
            len,
            kind: OriginKind::Added,
        }
    }

    pub(crate) fn anchor(src: usize) -> Self {
        Part {
            src,
            len: 0,
            kind: OriginKind::Anchor,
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

    /// 文字位置が決まった後で、出どころを本文の順の並びにする。`positions[塊][行内]` はその行内の
    /// 文字位置（末尾の 1 つは塊の終わり）、`content[塊]` はその塊の字を本文に数えるか、`counted[塊]`
    /// は位置の手がかりに使えるか、`end` は章の字数。
    pub(crate) fn finish(
        mut self,
        positions: &[Vec<usize>],
        content: &[bool],
        counted: &[bool],
        end: usize,
    ) -> Vec<OriginRun> {
        // ルビの親の字は、閉じる所で行内になる。中の画像などより後ろの行内なので、行内の順に直す。
        self.pieces.sort_by_key(|p| (p.block, p.inline));
        let mut runs: Vec<OriginRun> = Vec::with_capacity(self.pieces.len());
        let mut previous: Option<(usize, usize, usize)> = None;
        for Piece {
            block,
            inline,
            part,
        } in self.pieces
        {
            let counted = counted.get(block).copied().unwrap_or(true);
            let start = match previous {
                Some((b, i, next)) if (b, i) == (block, inline) => next,
                _ => positions
                    .get(block)
                    .and_then(|p| p.get(inline).or_else(|| p.last()))
                    .copied()
                    .unwrap_or(end),
            };
            let len = if content.get(block).copied().unwrap_or(true) {
                part.len
            } else {
                0
            };
            previous = Some((block, inline, start + len));
            runs.push(OriginRun {
                plain_start: start,
                plain_len: len,
                src: part.src,
                kind: part.kind,
                counted,
            });
        }
        runs
    }
}
