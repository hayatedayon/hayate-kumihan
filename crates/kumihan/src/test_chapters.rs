//! テストが使う乱数の章の作り方。クレートの中のテストと、`tools/verify` の「書き方を変えても結果が同じ」
//! 検査の両方が、このファイルを読む（`tools/verify` は `#[path]` で取り込むので、ここは std だけで書く）。
//! 乱数は決まった種の xorshift なので、同じ種からは毎回同じ章になる。

// 読む側によって使う物が違う。
#![allow(dead_code)]

/// 同じ種から同じ列を作る乱数。種は 0 以外。
pub(crate) struct Rng(pub(crate) u64);

impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub(crate) fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    pub(crate) fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}

/// 章の作り方。使う字の並び・行内の形・ブロックの形・クラスと、それぞれの数の上限。
///
/// 形の文字列の中の `{text}` は字の並び、`{pick:a|b}` は選んだ 1 つ、`{body}` は行内の列、
/// `{class}` はブロックごとに選んだクラスに置き換わる。
pub(crate) struct Spec<'a> {
    pub pieces: &'a [&'a str],
    pub pieces_max: usize,
    pub inlines: &'a [&'a str],
    pub inlines_max: usize,
    pub blocks: &'a [&'a str],
    pub blocks_max: usize,
    pub classes: &'a [&'a str],
}

impl Spec<'_> {
    pub(crate) fn text(&self, rng: &mut Rng) -> String {
        (0..1 + rng.below(self.pieces_max))
            .map(|_| rng.pick(self.pieces))
            .collect()
    }

    fn inline(&self, rng: &mut Rng) -> String {
        let mut rest = self.inlines[rng.below(self.inlines.len())];
        let mut out = String::new();
        while let Some(start) = rest.find('{') {
            out.push_str(&rest[..start]);
            let end = start + rest[start..].find('}').expect("閉じ括弧");
            let slot = &rest[start + 1..end];
            if slot == "text" {
                out.push_str(&self.text(rng));
            } else {
                let choices: Vec<&str> = slot
                    .strip_prefix("pick:")
                    .expect("知らない置き場")
                    .split('|')
                    .collect();
                out.push_str(rng.pick(&choices));
            }
            rest = &rest[end + 1..];
        }
        out.push_str(rest);
        out
    }

    fn block(&self, rng: &mut Rng) -> String {
        let body: String = (0..1 + rng.below(self.inlines_max))
            .map(|_| self.inline(rng))
            .collect();
        let class = rng.pick(self.classes);
        rng.pick(self.blocks)
            .replace("{class}", class)
            .replace("{body}", &body)
    }

    /// 章の `<body>` の中身。
    pub(crate) fn body(&self, rng: &mut Rng) -> String {
        (0..1 + rng.below(self.blocks_max))
            .map(|_| self.block(rng))
            .collect()
    }
}
