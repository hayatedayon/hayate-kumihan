//! 行を組み立てる道具 ([`Builder`]) の答えを、何をするにもその場で `html` に差し込んで
//! 全部を読み直す素朴な作り ([`Reference`]) と、乱数の操作で比べる。

use super::super::{kind_of, Kind};
use super::{Builder, Substrings};

/// 見本。行の長さの 2 乗の時間がかかる代わりに、読んで正しさが分かる。
/// 差し込んだマークアップから、ルビの中かどうかを読み直す。
#[derive(Default)]
struct Reference {
    html: String,
    plain: Vec<char>,
    /// 文字 i で開く要素を置く、`html` の中のバイトの位置。その文字がすでに
    /// 持つマークアップの前に置くので、あとから包んだ 2 つ目の要素は 1 つ目の外になる。
    starts: Vec<usize>,
    /// 文字 i で閉じる要素を置く、`html` の中のバイトの位置。同じ理由で、その文字がすでに
    /// 持つマークアップの後ろ。
    ends: Vec<usize>,
    /// 見えるものを何か書いたか
    filled: bool,
}

impl Reference {
    /// 作品の文字を 1 つ足す。
    fn text(&mut self, ch: char) {
        self.filled = self.filled || !(ch.is_whitespace() || ch == '\u{3000}');
        self.starts.push(self.html.len());
        self.plain.push(ch);
        match ch {
            '&' => self.html.push_str("&amp;"),
            '<' => self.html.push_str("&lt;"),
            '>' => self.html.push_str("&gt;"),
            _ => self.html.push(ch),
        }
        self.ends.push(self.html.len());
    }

    /// 文字ではないマークアップを足す。
    fn raw(&mut self, html: &str) {
        self.html.push_str(html);
    }

    /// 文字の代わりになるマークアップを足す。符号化の外の文字か改行。ただの文字には入らない
    /// (注記の対象にはできない) が、これがあれば行は空ではない。
    fn content(&mut self, html: &str) {
        self.filled = true;
        self.html.push_str(html);
    }

    /// 文字 `from..to` を要素で包む。
    ///
    /// それらの文字がすでに持つマークアップは、その内側に残る。同じ範囲のルビと傍点は、
    /// 片方の中にもう片方が入った 1 組にしなければならない。交差した 2 組は、
    /// ブラウザがどちらの指示も求めていない形に直してしまう。
    fn wrap(&mut self, from: usize, to: usize, open: &str, close: &str) {
        if from >= to || to > self.plain.len() {
            return;
        }
        let (opened, closed) = (open.len(), close.len());
        let start = self.starts[from];
        let end = self.ends[to - 1];
        self.html.insert_str(end, close);
        self.html.insert_str(start, open);
        for position in &mut self.starts[from + 1..to] {
            *position += opened;
        }
        for index in to..self.plain.len() {
            self.starts[index] += opened + closed;
        }
        for position in &mut self.ends[from..to - 1] {
            *position += opened;
        }
        for index in to - 1..self.plain.len() {
            self.ends[index] += opened + closed;
        }
    }

    /// 書いたものの中の、`target` の最後の出現の範囲。
    fn find_last(&self, target: &str) -> Option<(usize, usize)> {
        let needle: Vec<char> = target.chars().collect();
        if needle.is_empty() || needle.len() > self.plain.len() {
            return None;
        }
        (0..=self.plain.len() - needle.len())
            .rev()
            .find(|&from| self.plain[from..from + needle.len()] == needle[..])
            .map(|from| (from, from + needle.len()))
    }

    /// 書いたものの中の、`target` の最後の出現を包む。
    fn wrap_last(&mut self, target: &str, open: &str, close: &str) {
        if let Some((from, to)) = self.find_last(target) {
            self.wrap(from, to, open, close);
        }
    }

    /// 文字 `from..to` が、すでにルビの親文字に含まれる (範囲がルビを含む・ルビの中にある) か。
    fn is_in_ruby(&self, from: usize, to: usize) -> bool {
        let before = &self.html[..self.starts[from]];
        let inside = &self.html[self.starts[from]..self.ends[to - 1]];
        inside.contains("<ruby")
            || before.matches("<ruby").count() > before.matches("</ruby>").count()
    }
}

/// Where the base of a ruby annotation starts when the text did not say.
/// It is the run of characters of the same kind at the end of the line:
/// `その日本語《にほんご》` annotates `日本語`, not `その日本語`.
fn ruby_base_start(plain: &[char]) -> usize {
    let Some(&last) = plain.last() else {
        return 0;
    };
    let kind = kind_of(last);
    if kind == Kind::Other {
        return plain.len() - 1;
    }
    let mut from = plain.len();
    while from > 0 && kind_of(plain[from - 1]) == kind {
        from -= 1;
    }
    from
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn word(&mut self, letters: &[char], longest: usize) -> String {
        (0..1 + self.below(longest))
            .map(|_| letters[self.below(letters.len())])
            .collect()
    }

    /// 空でない範囲 `from..to` (`to <= len`)。
    fn range(&mut self, len: usize) -> (usize, usize) {
        let from = self.below(len);
        (from, from + 1 + self.below(len - from))
    }
}

/// 遠くの字を指す道と、後でまとめて並べる道を、短い行でも通るようにしきい値を下げる。
#[test]
fn the_builder_writes_what_inserting_everything_in_place_writes() {
    const LETTERS: &[char] = &['あ', 'い', '漢', 'ア', 'a', '<', '&', '　'];
    const TAGS: &[(&str, &str)] = &[
        ("<em>", "</em>"),
        ("<strong>", "</strong>"),
        ("<span class=\"x\">", "</span>"),
    ];
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for case in 0..6_000 {
        let letters = &LETTERS[..2 + random.below(LETTERS.len() - 1)];
        let targets: Vec<String> = (0..6).map(|_| random.word(letters, 3)).collect();
        let line: Vec<char> = targets
            .iter()
            .map(|target| format!("［＃「{target}」に傍点］"))
            .collect::<String>()
            .chars()
            .collect();
        let mut builder = Builder::new(&line);
        builder.near = random.below(5);
        builder.insert_near = random.below(60);
        let mut reference = Reference::default();
        for step in 0..random.below(80) {
            let at = format!("case {case}, step {step}");
            let len = reference.plain.len();
            match random.below(12) {
                0 => {
                    builder.raw("<i></i>");
                    reference.raw("<i></i>");
                }
                1 => {
                    builder.content("<br />");
                    reference.content("<br />");
                }
                2 if len > 0 => {
                    let (from, to) = random.range(len);
                    let (open, close) = TAGS[random.below(TAGS.len())];
                    builder.wrap(from, to, open, close);
                    reference.wrap(from, to, open, close);
                }
                3 if len > 0 => {
                    let start = builder.ruby_base_start();
                    assert_eq!(start, ruby_base_start(&reference.plain), "{at}");
                    builder.wrap_ruby(start, len, "<ruby>", "<rt>r</rt></ruby>");
                    reference.wrap(start, len, "<ruby>", "<rt>r</rt></ruby>");
                }
                4 if len > 0 => {
                    let (from, to) = random.range(len);
                    let inside = reference.is_in_ruby(from, to);
                    assert_eq!(builder.is_in_ruby(from, to), inside, "{at}");
                    if !inside {
                        builder.wrap_ruby(from, to, "<ruby>", "<rt>s</rt></ruby>");
                        reference.wrap(from, to, "<ruby>", "<rt>s</rt></ruby>");
                    }
                }
                5 | 6 => {
                    let target = &targets[random.below(targets.len())];
                    assert_eq!(
                        builder.find_last(target),
                        reference.find_last(target),
                        "{at}: {target}"
                    );
                    let (open, close) = TAGS[random.below(TAGS.len())];
                    builder.wrap_last(target, open, close);
                    reference.wrap_last(target, open, close);
                }
                _ => {
                    for ch in random.word(letters, 4).chars() {
                        builder.text(ch);
                        reference.text(ch);
                    }
                }
            }
        }
        assert_eq!(builder.len(), reference.plain.len(), "case {case}");
        assert_eq!(builder.filled(), reference.filled, "case {case}");
        assert_eq!(builder.into_html(), reference.html, "case {case}");
    }
}

#[test]
fn the_index_of_a_long_text_answers_like_a_plain_search() {
    const LETTERS: &[char] = &['あ', 'い', '漢', 'a'];
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    for case in 0..100 {
        let letters = &LETTERS[..1 + random.below(LETTERS.len())];
        let mut text = String::new();
        let unit = random.word(letters, 40);
        while text.len() <= 1500 {
            text.push_str(&unit);
            text.push_str(&random.word(letters, 8));
        }
        let mut index = Substrings {
            factor: 0,
            ..Default::default()
        };
        for _ in 0..50 {
            let target = random.word(LETTERS, 6);
            assert_eq!(
                index.contains(&text, &target),
                text.contains(&target),
                "case {case}: {target}"
            );
        }
        assert!(index.index.get().is_some());
    }
}

#[test]
fn searches_in_the_index_of_a_long_text_take_linear_time() {
    crate::test_scaling::assert_not_quadratic("長い字の索引で探す", 5_000, |n| {
        let text = "あ".repeat(n * 4);
        let start = crate::test_scaling::Stopwatch::start();
        let mut index = Substrings {
            factor: 0,
            ..Default::default()
        };
        for _ in 0..n {
            assert!(!index.contains(&text, "い"));
        }
        start.elapsed()
    });
}
