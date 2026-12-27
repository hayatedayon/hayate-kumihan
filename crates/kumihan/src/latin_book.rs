//! 日本語・中国語・韓国語以外の言語の本（欧文の本）の判定。
//!
//! 本の言語（書いていなければ設定の既定の言語）が、漢字の地域を決めないほかの言語なら欧文の本にする。
//! ただし本全体に散らした章から取る見本に漢字・かな・ハングルが多い本（言語の書き間違い）は、欧文の本にしない。
//! 見本は本の中身だけで決まるので、同じ本はどの章からどの順で組んでも同じ答えになる。

use unicode_script::{Script, UnicodeScript};

use crate::{Book, LayoutSettings, Result};

/// 見本にする字（`char::is_alphabetic`）の数と、そのうち 1 章から取る上限。欧文の長い前付けがあっても、
/// 後ろの章を見る。以下の定数を変えると同じ本の答えが変わるので、ページ割りの版を上げる。
const SAMPLE_LETTERS: usize = 4_000;
const CHAPTER_LETTERS: usize = 500;
/// 見本の漢字・かな・ハングルが、これ（百分率）を超えたら欧文の本にしない。
const CJK_PERCENT: usize = 20;
/// 1 章で読む XHTML の量と、本全体で読む量の上限。章を 1 つずつ組むときに、本の大きさで時間が伸びないように。
const CHAPTER_BYTES: usize = 64 * 1024;
const BOOK_BYTES: usize = 1024 * 1024;
/// 見本の章を本全体に散らす数と、読む章の数の上限。
const SPREAD: usize = 8;
const MAX_CHAPTERS: usize = 256;

/// 本と設定の言語だけで見て、欧文の本か。本の言語が何も決めないときは、設定の既定の言語で決める。
pub(crate) fn names_latin(book: &Book, settings: &LayoutSettings) -> bool {
    book.metadata()
        .latin_by_language()
        .unwrap_or_else(|| settings.default_latin())
}

/// 本の見本に、漢字・かな・ハングルが多いか。
/// 読み直せば読めるかもしれない失敗は `Err` で返すので、呼ぶ側はその答えを覚えない。
pub(crate) fn mostly_cjk(book: &Book) -> Result<bool> {
    sample(book).map(|sample| sample.cjk * 100 > sample.letters * CJK_PERCENT)
}

/// 見本の数え。
struct Sample {
    /// 読んだ章の数（字の無い章も数える）。
    chapters: usize,
    letters: usize,
    cjk: usize,
}

/// 読む順の章（`linear`）から見本を取る。欧文の章が先に続く本でも後ろを見るように、章を `SPREAD` 個おきに
/// 本全体へ散らして読み、次にその 1 つ後ろを読む（章が `SPREAD` 以下なら先頭から順）。
/// 中身が壊れて読めない章は、字の無い章として数える。読み直せば読めるかもしれない失敗は、そのまま返す。
fn sample(book: &Book) -> Result<Sample> {
    let linear: Vec<_> = book.chapter_refs().filter(|c| c.linear()).collect();
    let step = linear.len().div_ceil(SPREAD).max(1);
    let order = (0..step).flat_map(|from| linear.iter().skip(from).step_by(step));
    let mut out = Sample {
        chapters: 0,
        letters: 0,
        cjk: 0,
    };
    let mut bytes = 0usize;
    for chapter in order.take(MAX_CHAPTERS) {
        if out.letters >= SAMPLE_LETTERS || bytes >= BOOK_BYTES {
            break;
        }
        out.chapters += 1;
        let whole = match chapter.xhtml() {
            Ok(whole) => whole,
            Err(error) if !crate::book::is_retryable_read(&error) => continue,
            Err(error) => return Err(error),
        };
        // 本文は `<body` から読む（頭の大きな `<style>` で本文に届かないことがないように）。
        // 探した分も、本全体で読む量に入れる。
        let reach = &whole[..whole.floor_char_boundary(BOOK_BYTES - bytes)];
        let start = crate::html::body_start(reach);
        let rest = &reach[start.unwrap_or(0)..];
        let head = &rest[..rest.floor_char_boundary(CHAPTER_BYTES)];
        // `<body` が無いときは、終わりまで探している。
        bytes += start.map_or(reach.len(), |start| start + head.len());
        let want = CHAPTER_LETTERS.min(SAMPLE_LETTERS - out.letters);
        for c in crate::html::plain_text_of_markup_letters(head, chapter.href(), want)
            .chars()
            .filter(|c| c.is_alphabetic())
            .take(want)
        {
            out.letters += 1;
            out.cjk += usize::from(
                c == 'ー'
                    || matches!(
                        c.script(),
                        Script::Han | Script::Hiragana | Script::Katakana | Script::Hangul
                    ),
            );
        }
    }
    Ok(out)
}

/// 欧文の本か。
#[cfg(test)]
pub(crate) fn is_latin(book: &Book, settings: &LayoutSettings) -> bool {
    names_latin(book, settings) && !mostly_cjk(book).unwrap_or(false)
}

#[cfg(test)]
mod tests;
