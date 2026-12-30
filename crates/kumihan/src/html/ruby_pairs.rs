//! ルビの親の字と読みの組（CSS Ruby の組の決まり）。行と `<br>` でルビを分ける所に使う。

/// 組 1 つの終わり。組は読む順に並び、どちらの位置も減らない。空の側のある組は、前の組と同じ
/// 位置を持つ。位置は前へ進みながら 1 回だけたどる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RubyPair {
    /// 親の字の終わり。字の番号で、`<br>` も 1 字に数える。
    pub base_end: u32,
    /// 読みの終わり。読みの文字列のバイトの位置。
    pub rt_end: u32,
}

/// 開いている `ruby` の組を作っている途中。親の字が並んでから読みが並ぶ書き方では、n 番目の
/// 親の字と n 番目の読みを組にする。組が 1 つのルビでは、場所を確保しない。
#[derive(Default)]
pub(crate) struct Pairing {
    /// 読みをまだ受けていない親の字の終わり。先頭は `next`、続きは `waiting`。
    next: Option<u32>,
    waiting: std::collections::VecDeque<u32>,
    /// 今の並びで読みが来たか。来た後に親の字が来たら、並びを改める。
    read: bool,
    /// 最後の親の字の終わりと、最後の読みの終わり。
    base_end: u32,
    rt_end: u32,
    first: Option<RubyPair>,
    pairs: Vec<RubyPair>,
}

impl Pairing {
    /// 親の字が `end` 字まで来た。
    pub(crate) fn base(&mut self, end: usize) {
        let end = position(end);
        if end <= self.base_end {
            return;
        }
        if std::mem::take(&mut self.read) {
            self.leave_unread();
        }
        self.base_end = end;
        if self.next.is_none() {
            self.next = Some(end);
        } else {
            self.waiting.push_back(end);
        }
    }

    /// `ruby` の終わりで、組が 1 つまでにしかならないか。親の字は `base` 字で、`open` は読みが
    /// 閉じていないこと。
    #[inline]
    pub(crate) fn is_single(&self, base: usize, open: bool) -> bool {
        self.pairs.is_empty()
            && self.next.is_none()
            && base <= self.base_end as usize
            && (self.first.is_none() || !open)
    }

    /// 読みが 1 つ、`end` バイトまで来た。組にする親の字が無ければ、空の親の字と組にする。
    pub(crate) fn reading(&mut self, end: usize) {
        let end = position(end);
        self.read = true;
        // 親の字も読みも進まない組は作らない（`rtc` の中の `rt` は、読みに字を足さない）。
        if self.next.is_none() && end == self.rt_end {
            return;
        }
        self.rt_end = end;
        let base_end = match self.next.take() {
            Some(base_end) => {
                self.next = self.waiting.pop_front();
                base_end
            }
            None => self.base_end,
        };
        self.push(base_end);
    }

    /// 読みの足りない親の字を、空の読みと組にする。
    fn leave_unread(&mut self) {
        while let Some(base_end) = self.next.take() {
            self.next = self.waiting.pop_front();
            self.push(base_end);
        }
    }

    /// 字の無い親の字が 1 つ閉じた。字が無くても親の字の 1 つに数える。
    pub(crate) fn empty_base(&mut self) {
        if std::mem::take(&mut self.read) {
            self.leave_unread();
        }
        if self.next.is_none() {
            self.next = Some(self.base_end);
        } else {
            self.waiting.push_back(self.base_end);
        }
    }

    /// 次に来る親の字が入る組の番号。できた組と、読みを待つ親の字を数える。
    pub(crate) fn next_base(&self) -> u32 {
        let formed = self.pairs.len().max(usize::from(self.first.is_some()));
        let waiting = if self.read {
            0
        } else {
            usize::from(self.next.is_some()) + self.waiting.len()
        };
        position(formed + waiting)
    }

    fn push(&mut self, base_end: u32) {
        let pair = RubyPair {
            base_end,
            rt_end: self.rt_end,
        };
        match self.first {
            None => self.first = Some(pair),
            Some(first) => {
                if self.pairs.is_empty() {
                    self.pairs.reserve_exact(4);
                    self.pairs.push(first);
                }
                self.pairs.push(pair);
            }
        }
    }

    /// `ruby` の終わり。親の字は `base` 字、読みは `rt` バイト。組が 1 つまでなら空。
    pub(crate) fn finish(mut self, base: usize, rt: usize) -> Vec<RubyPair> {
        if rt == 0 {
            return Vec::new();
        }
        self.base(base);
        self.leave_unread();
        self.pairs
    }
}

fn position(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}
