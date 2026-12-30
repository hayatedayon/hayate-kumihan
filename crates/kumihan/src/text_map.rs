//! 絵として見せるページの、字の位置。画像の上の割合で持つので、PDF に限らず、
//! 絵の上に字を重ねる形式で同じに使える。今作るのは PDF だけ。

/// 割合の 1 にあたる値。
pub(crate) const UNIT: f64 = 65535.0;

/// 続きの印: 見えない字。
pub(crate) const RUN_INVISIBLE: u8 = 1;
/// 続きの印: 字の幅が近似。
pub(crate) const RUN_APPROXIMATE: u8 = 2;
/// `edge_starts` を置く、続きの間隔。
pub(crate) const EDGE_STRIDE: usize = 64;

/// 1 ページの字の位置。字の番号は、章の本文を Unicode のスカラー値で数える。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PageTextMap {
    /// 行（章の段落）の、本文の中の始まりと字数。
    pub(crate) lines: Box<[MapLine]>,
    /// 字の続き。本文の順。
    pub(crate) runs: Box<[MapRun]>,
    /// 2 字以上の続きの、字ごとの終わり。続きの読む向きの始まりから測り、
    /// 続きの長さを 65535 とする。続きの順に、字数の数ずつ並ぶ。
    pub(crate) edges: Box<[u16]>,
    /// 続き 64 個ごとの、その続きの `edges` の始まり。ある続きの始まりは、
    /// ここから前の続き（63 個まで）の字数を足して求める。
    pub(crate) edge_starts: Box<[u32]>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MapLine {
    pub(crate) start: u32,
    pub(crate) chars: u32,
}

/// 続きの読む向き（画像の上で）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunDirection {
    Right,
    Left,
    Down,
    Up,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MapRun {
    /// 先頭の字の番号。
    pub(crate) first: u32,
    pub(crate) chars: u16,
    pub(crate) direction: RunDirection,
    pub(crate) flags: u8,
    /// 続きを囲む矩形の左上（画像の割合 × 65535）。
    pub(crate) x: u16,
    pub(crate) y: u16,
    /// 読む向きの長さと、行の太さ。
    pub(crate) along: u16,
    pub(crate) across: u16,
}

impl PageTextMap {
    /// `text`（章の平文）の初めの段落が、行の始まりと字数のとおりか。
    pub(crate) fn matches(&self, text: &str) -> bool {
        let mut paragraphs = text.split('\n');
        let mut start = 0u32;
        self.lines.iter().all(|line| {
            let Some(chars) = paragraphs
                .next()
                .and_then(|paragraph| u32::try_from(paragraph.chars().count()).ok())
            else {
                return false;
            };
            let matched = line.start == start && line.chars == chars;
            start = start.saturating_add(chars).saturating_add(1);
            matched
        })
    }

    /// 持つメモリの大きさ。
    pub(crate) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + std::mem::size_of_val(&*self.lines)
            + std::mem::size_of_val(&*self.runs)
            + std::mem::size_of_val(&*self.edges)
            + std::mem::size_of_val(&*self.edge_starts)
    }
}
