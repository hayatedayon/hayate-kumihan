//! 録音の区切りの、本が覚える形と、時刻から引く表。
//!
//! 公開の [`OverlayClip`] は引く時に作り、覚えるのは番号と時刻と要素名だけにする。

use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::Arc;

use crate::book::{MediaOverlay, OverlayClip, OverlayStructure};

/// 番号が指す物の無い印。
const NONE: u32 = u32::MAX;
/// 区切りの章が、overlay の章と同じ印。
const OWN: u32 = u32::MAX - 1;

/// 区切りの `text` が指す章。
#[derive(Debug, Clone, Copy, Default)]
pub(crate) enum TextAt {
    /// ファイルを書いていない。overlay の章。
    #[default]
    Own,
    /// 章でないファイル。
    Outside,
    Chapter(usize),
}

/// 本全体の録音で覚えてよいバイト数（見積もり）。
const MAX_OVERLAY_BYTES: usize = 128 << 20;

/// 共有の文字列 1 つの、字のほかの分（参照の数と、表の項目）。
const STRING_BYTES: usize = 48;

/// SMIL 1 つから読んだ区切り。同じ SMIL を指す overlay は、これを分け合う。
#[derive(Debug, Default, PartialEq)]
pub(crate) struct OverlayData {
    clips: Vec<StoredClip>,
    nodes: Vec<Node>,
    /// 区切りが名指す `id` を続けて入れる。
    fragments: String,
    /// 区切りが名指した章。重ねては持たない。
    named: Vec<u32>,
    names: Vec<Arc<str>>,
    kinds: Vec<Arc<str>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct StoredClip {
    begin: u64,
    /// 0 は終わりが無い。終わりは始めより後なので、0 にはならない。
    end: u64,
    audio: u32,
    /// いちばん内側の構造。無ければ [`NONE`]。
    node: u32,
    /// `fragments` の中の始めと長さ。長さ 0 は名指し無し。
    fragment: (u32, u32),
    /// 章の番号。[`OWN`] は overlay の章、[`NONE`] は章でない。
    chapter: u32,
}

/// `epub:type` を持つ要素 1 つ。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Node {
    kind: u32,
    parent: u32,
}

impl OverlayData {
    pub(crate) fn len(&self) -> usize {
        self.clips.len()
    }

    pub(crate) fn fragment(&self, clip: usize) -> Option<&str> {
        let (start, length) = self.clips[clip].fragment;
        (length > 0).then(|| &self.fragments[start as usize..][..length as usize])
    }

    /// 区切り `clip` の章。`own` は overlay の章。
    pub(crate) fn chapter_of(&self, clip: usize, own: Option<usize>) -> Option<usize> {
        match self.clips[clip].chapter {
            OWN => own,
            NONE => None,
            chapter => Some(chapter as usize),
        }
    }

    /// `text` で章 `chapter` を名指した区切りがあるか。
    pub(crate) fn names_chapter(&self, chapter: usize) -> bool {
        u32::try_from(chapter).is_ok_and(|chapter| self.named.contains(&chapter))
    }

    pub(crate) fn times(&self, clip: usize) -> (&str, u64, Option<u64>) {
        let stored = &self.clips[clip];
        let end = (stored.end > 0).then_some(stored.end);
        (&self.names[stored.audio as usize], stored.begin, end)
    }

    fn structures(&self, mut node: u32) -> Vec<OverlayStructure> {
        let mut found = Vec::new();
        while let Some(&Node { kind, parent }) = self.nodes.get(node as usize) {
            found.push(OverlayStructure {
                epub_type: self.kinds[kind as usize].to_string(),
                element: node + 1,
            });
            node = parent;
        }
        found.reverse();
        found
    }
}

impl MediaOverlay {
    /// The clips in document order, without their place in the text:
    /// [`range`](OverlayClip::range) and [`anchor`](OverlayClip::anchor) are
    /// `None`. Each clip is made as it is asked for.
    pub fn clips(&self) -> impl DoubleEndedIterator<Item = OverlayClip> + ExactSizeIterator + '_ {
        (0..self.data.len()).map(|index| self.clip(index))
    }

    /// 区切り `index` を、公開の形にする。場所は入れない。
    pub(crate) fn clip(&self, index: usize) -> OverlayClip {
        let stored = self.data.clips[index];
        OverlayClip {
            fragment: self.data.fragment(index).map(str::to_string),
            audio_href: Arc::clone(&self.data.names[stored.audio as usize]),
            clip_begin_ms: stored.begin,
            clip_end_ms: (stored.end > 0).then_some(stored.end),
            chapter_index: self.data.chapter_of(index, self.chapter_index),
            overlay_index: self.index,
            clip_index: index,
            structures: self.data.structures(stored.node),
            range: None,
            anchor: None,
        }
    }
}

/// 本全体の録音に使ってよい残り。同じ字は 1 度だけ持ち、1 度だけ数える。
#[derive(Debug)]
pub(crate) struct OverlayBudget {
    left: usize,
    strings: HashSet<Arc<str>>,
    /// 上限で入らなかった物がある。
    spent: bool,
}

impl OverlayBudget {
    pub(crate) fn new() -> Self {
        #[cfg(test)]
        let limit = TEST_MAX_BYTES.get().unwrap_or(MAX_OVERLAY_BYTES);
        #[cfg(not(test))]
        let limit = MAX_OVERLAY_BYTES;
        OverlayBudget {
            left: limit,
            strings: HashSet::new(),
            spent: false,
        }
    }

    pub(crate) fn is_spent(&self) -> bool {
        self.spent
    }

    /// `bytes` を残りから引く。足りなければ、それ以後は何も入れない。
    pub(crate) fn charge(&mut self, bytes: usize) -> bool {
        match self.left.checked_sub(bytes).filter(|_| !self.spent) {
            Some(left) => self.left = left,
            None => self.spent = true,
        }
        !self.spent
    }

    fn intern(&mut self, text: &str) -> Option<Arc<str>> {
        if let Some(held) = self.strings.get(text) {
            return Some(Arc::clone(held));
        }
        if !self.charge(STRING_BYTES + text.len()) {
            return None;
        }
        let held: Arc<str> = Arc::from(text);
        self.strings.insert(Arc::clone(&held));
        Some(held)
    }
}

/// [`OverlayData`] を組み立てる。どれも、上限に当たれば入れずに `None`。
#[derive(Default)]
pub(crate) struct OverlayBuilder {
    data: OverlayData,
    names: HashMap<Arc<str>, u32>,
    kinds: HashMap<Arc<str>, u32>,
}

impl OverlayBuilder {
    pub(crate) fn len(&self) -> usize {
        self.data.len()
    }

    /// `parent`（無ければ `None`）の中の、`epub:type` が `kind` の要素。
    pub(crate) fn node(
        &mut self,
        kind: &str,
        parent: Option<u32>,
        budget: &mut OverlayBudget,
    ) -> Option<u32> {
        let kind = string(&mut self.data.kinds, &mut self.kinds, kind, budget)?;
        if !budget.charge(size_of::<Node>()) {
            return None;
        }
        let index = u32::try_from(self.data.nodes.len()).ok()?;
        self.data.nodes.push(Node {
            kind,
            parent: parent.unwrap_or(NONE),
        });
        Some(index)
    }

    pub(crate) fn clip(
        &mut self,
        (fragment, text): (&str, TextAt),
        audio: &str,
        (begin, end): (u64, Option<u64>),
        node: Option<u32>,
        budget: &mut OverlayBudget,
    ) -> Option<()> {
        let audio = string(&mut self.data.names, &mut self.names, audio, budget)?;
        if !budget.charge(size_of::<StoredClip>() + fragment.len()) {
            return None;
        }
        let start = u32::try_from(self.data.fragments.len()).ok()?;
        let length = u32::try_from(fragment.len()).ok()?;
        self.data.fragments.push_str(fragment);
        let chapter = match text {
            TextAt::Own => OWN,
            TextAt::Outside => NONE,
            TextAt::Chapter(chapter) => {
                let chapter = u32::try_from(chapter).ok()?;
                // 章の数には本を開く時の上限がある。
                if !self.data.named.contains(&chapter) {
                    self.data.named.push(chapter);
                }
                chapter
            }
        };
        self.data.clips.push(StoredClip {
            begin,
            end: end.filter(|&end| end > begin).unwrap_or(0),
            audio,
            node: node.unwrap_or(NONE),
            fragment: (start, length),
            chapter,
        });
        Some(())
    }

    pub(crate) fn finish(mut self) -> OverlayData {
        self.data.clips.shrink_to_fit();
        self.data.nodes.shrink_to_fit();
        self.data.fragments.shrink_to_fit();
        self.data
    }
}

/// `list` の中の `text` の番号。無ければ足す。
fn string(
    list: &mut Vec<Arc<str>>,
    known: &mut HashMap<Arc<str>, u32>,
    text: &str,
    budget: &mut OverlayBudget,
) -> Option<u32> {
    if let Some(&index) = known.get(text) {
        return Some(index);
    }
    let held = budget.intern(text)?;
    let index = u32::try_from(list.len()).ok()?;
    list.push(Arc::clone(&held));
    known.insert(held, index);
    Some(index)
}

/// 読む順と、音声の名前ごとの「この時刻からはこの区切り」の表。本ごとに 1 度作る。
#[derive(Debug)]
pub(crate) struct OverlayIndex {
    /// 読む順の overlay の番号。章の順で、章の分からない物は後ろ。
    pub(crate) order: Vec<usize>,
    audio: HashMap<Arc<str>, Vec<Segment>>,
}

/// `from` から次の項目の `from` までを持つ区切り。持つ区切りが無ければ `overlay` が [`NONE`]。
#[derive(Debug, Clone, Copy)]
struct Segment {
    from: u64,
    overlay: u32,
    clip: u32,
}

/// 並べる区切り。大小は、始めと読む順で決まる。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Span {
    begin: u64,
    rank: u32,
    /// 0 は終わりが無い。
    end: u64,
    overlay: u32,
    clip: u32,
}

impl OverlayIndex {
    pub(crate) fn new(overlays: &[MediaOverlay]) -> Self {
        let mut order: Vec<usize> = (0..overlays.len()).collect();
        order.sort_by_key(|&i| overlays[i].chapter_index.unwrap_or(usize::MAX));
        // 同じ中身を分け合う overlay は、読む順で後の 1 つだけを見る。時刻が同じ区切りは後が勝つ。
        let data = |i: usize| Arc::as_ptr(&overlays[i].data);
        let last: HashMap<_, usize> = order.iter().map(|&i| (data(i), i)).collect();
        let mut files: HashMap<Arc<str>, Vec<Span>> = HashMap::new();
        let mut rank = 0u32;
        for &i in order.iter().filter(|&&i| last[&data(i)] == i) {
            let data = &overlays[i].data;
            for (clip, stored) in data.clips.iter().enumerate() {
                let span = Span {
                    begin: stored.begin,
                    rank,
                    end: stored.end,
                    overlay: i as u32,
                    clip: clip as u32,
                };
                rank = rank.saturating_add(1);
                let name = &data.names[stored.audio as usize];
                match files.get_mut(name) {
                    Some(spans) => spans.push(span),
                    None => {
                        files.insert(Arc::clone(name), vec![span]);
                    }
                }
            }
        }
        let audio = files
            .into_iter()
            .map(|(name, spans)| (name, timeline(spans)))
            .collect();
        OverlayIndex { order, audio }
    }

    pub(crate) fn has_audio(&self, name: &str) -> bool {
        self.audio.contains_key(name)
    }

    /// 音声 `name` の `time` を持つ区切りの (overlay, 区切り) の番号。
    pub(crate) fn at(&self, name: &str, time: u64) -> Option<(usize, usize)> {
        let segments = self.audio.get(name)?;
        let after = segments.partition_point(|segment| segment.from <= time);
        let segment = segments.get(after.checked_sub(1)?)?;
        (segment.overlay != NONE).then_some((segment.overlay as usize, segment.clip as usize))
    }
}

/// 鳴っている区切りのうち、始めがいちばん後（同じなら読む順で後）の物が変わる時刻を並べる。
fn timeline(mut spans: Vec<Span>) -> Vec<Segment> {
    spans.sort_unstable();
    let mut segments: Vec<Segment> = Vec::new();
    let mut playing: BinaryHeap<Span> = BinaryHeap::new();
    let mut next = 0;
    loop {
        let begins = spans.get(next).map(|span| span.begin);
        let ends = playing.peek().map(|span| span.end).filter(|&end| end > 0);
        let Some(now) = begins.into_iter().chain(ends).min() else {
            break;
        };
        while let Some(&span) = spans.get(next).filter(|span| span.begin == now) {
            playing.push(span);
            next += 1;
        }
        // 上に出た分だけ捨てる。下に残った終わった区切りは、上に出た時に捨てる。
        while playing
            .peek()
            .is_some_and(|span| span.end > 0 && span.end <= now)
        {
            playing.pop();
        }
        let (overlay, clip) = playing
            .peek()
            .map_or((NONE, 0), |span| (span.overlay, span.clip));
        if segments
            .last()
            .is_none_or(|last| (last.overlay, last.clip) != (overlay, clip))
        {
            segments.push(Segment {
                from: now,
                overlay,
                clip,
            });
        }
    }
    segments.shrink_to_fit();
    segments
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_MAX_BYTES: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 語 1 区切りの長い本（80 万区切り、要素名 8 字）が、上限の 7 割に収まる。
    #[test]
    fn a_long_book_with_a_clip_for_every_word_fits() {
        let each = size_of::<StoredClip>() + 8;
        assert!(800_000 * each <= MAX_OVERLAY_BYTES / 10 * 7, "{each}");
    }
}
