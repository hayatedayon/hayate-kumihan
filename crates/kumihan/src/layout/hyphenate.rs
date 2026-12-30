//! TeX 形式の切れ目の型を読み、Liang の方法（TeX と同じ）で語の切れ目を返す。
//!
//! 型は `.hy1p2h3` の並びで、字の間の数字がその場所の強さを表す（奇数なら切れる）。語を
//! `.` で囲み、すべての位置から型に当てはまる並びを引いて、場所ごとにいちばん大きい数字を取る。
//! 例外の語（`as-so-ciate`）に載る語は、型を見ずに、書かれた所だけで切る。
//!
//! 型の文字列はアプリが渡せる信頼できない入力として扱い、大きさと数に上限を置く。読む時間と
//! メモリは入力の大きさに（整列の対数を除いて）比例し、語 1 つの仕事は「語の長さ × 型の長さ」で、
//! どちらも上限がある。作った木の大きさは節の数の上限で押さえる（節 1 つは 16 バイトと枝 8 バイト）。
//!
//! 同梱の辞書は、同じ読み方で作った木を配列のソース（`hyphenate/en_us.rs`）にして持ち、実行時には
//! 読まない。型のファイルを変えたら、テスト `the_bundled_dictionary_matches_its_source` を
//! 環境変数 `KUMIHAN_WRITE_DICTIONARY` を付けて走らせて作り直す。

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroU32;

use crate::error::{Error, ErrorKind, Result};

#[cfg(feature = "hyphenation-en")]
mod en_us;

/// 同梱する英語（米）の型。著作権の表示と利用条件は、ファイルの頭にある。
#[cfg(test)]
const EN_US_TEX: &str = include_str!("../../data/hyph-en-us.tex");

/// 言語の札の主言語・文字体系・地域を 1 語に詰めたもの。主言語は英字 2〜3 字、文字体系は
/// [`SCRIPTS`] に載る 4 字、地域は英字 2 字か数字 3 桁。`en-US` は同梱の辞書の言語なので `en` と
/// 同じにする。0 は「言語が分からない」。
///
/// 下の 15 ビットが主言語（1 字 5 ビット、頭の字が上）、次の 10 ビットが地域、次の 1 ビットが
/// 地域が数字かどうか、次の 5 ビットが文字体系の番号（0 は指定なし）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Tag(u32);

const REGION_SHIFT: u32 = 15;
const DIGITS: u32 = 1 << 25;
const SCRIPT_SHIFT: u32 = 26;
const PRIMARY: u32 = (1 << REGION_SHIFT) - 1;
const REGION: u32 = (DIGITS | (DIGITS - 1)) & !PRIMARY;
const SCRIPT: u32 = 31 << SCRIPT_SHIFT;

/// 札の中で見分ける文字体系（ISO 15924）。ここに無い文字体系は、指定が無いのと同じに扱う。
const SCRIPTS: [&str; 31] = [
    "adlm", "arab", "armn", "beng", "cher", "cyrl", "deva", "ethi", "geor", "glag", "goth", "grek",
    "gujr", "guru", "hebr", "knda", "laoo", "latn", "mlym", "mong", "mymr", "nkoo", "orya", "sinh",
    "syrc", "taml", "telu", "tfng", "thaa", "thai", "tibt",
];

/// 3 字の札と古い書き方を、同じ言語の札にそろえる。
const ALIASES: &[(&str, &str)] = &[
    ("afr", "af"),
    ("ara", "ar"),
    ("arm", "hy"),
    ("baq", "eu"),
    ("bel", "be"),
    ("bul", "bg"),
    ("cat", "ca"),
    ("ces", "cs"),
    ("cym", "cy"),
    ("cze", "cs"),
    ("dan", "da"),
    ("deu", "de"),
    ("dut", "nl"),
    ("ell", "el"),
    ("eng", "en"),
    ("est", "et"),
    ("eus", "eu"),
    ("fin", "fi"),
    ("fra", "fr"),
    ("fre", "fr"),
    ("geo", "ka"),
    ("ger", "de"),
    ("gle", "ga"),
    ("glg", "gl"),
    ("gre", "el"),
    ("hrv", "hr"),
    ("hun", "hu"),
    ("hye", "hy"),
    ("ice", "is"),
    ("ind", "id"),
    ("isl", "is"),
    ("ita", "it"),
    ("kat", "ka"),
    ("lat", "la"),
    ("lav", "lv"),
    ("lit", "lt"),
    ("may", "ms"),
    ("msa", "ms"),
    ("nld", "nl"),
    ("no", "nb"),
    ("nob", "nb"),
    ("nno", "nn"),
    ("nor", "nb"),
    ("pol", "pl"),
    ("por", "pt"),
    ("ron", "ro"),
    ("rum", "ro"),
    ("rus", "ru"),
    ("slk", "sk"),
    ("slo", "sk"),
    ("slv", "sl"),
    ("spa", "es"),
    ("srp", "sr"),
    ("swe", "sv"),
    ("tur", "tr"),
    ("ukr", "uk"),
    ("wel", "cy"),
];

/// 英字の並びを 1 字 5 ビットで詰める。
fn pack(letters: &str) -> u32 {
    letters.bytes().fold(0, |n, b| {
        (n << 5) | u32::from(b.to_ascii_lowercase() - b'a' + 1)
    })
}

fn unpack(bits: u32, out: &mut String) {
    for shift in [10, 5, 0] {
        if let Some(letter) = u8::try_from((bits >> shift) & 31)
            .ok()
            .filter(|&n| (1..=26).contains(&n))
        {
            out.push(char::from(b'a' + letter - 1));
        }
    }
}

impl Tag {
    pub(crate) const EN: Self = Self((5 << 5) | 14);

    /// 札から主言語・文字体系・地域を取る。方言などの後ろの部分は使わない。主言語が英字 2〜3 字で
    /// ない札は `None`。
    pub(crate) fn of(tag: &str) -> Option<Self> {
        let mut parts = tag.trim().split(['-', '_', '.', '@']).peekable();
        let primary = parts.next().unwrap_or("");
        let primary = ALIASES
            .iter()
            .find(|(from, _)| primary.eq_ignore_ascii_case(from))
            .map_or(primary, |&(_, to)| to);
        if !(2..=3).contains(&primary.len()) || !primary.bytes().all(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        let mut packed = pack(primary);
        if let Some(script) = parts.next_if(|part| part.len() == 4) {
            if let Some(at) = SCRIPTS.iter().position(|s| script.eq_ignore_ascii_case(s)) {
                // 番号は 1〜31。
                packed |= (at as u32 + 1) << SCRIPT_SHIFT;
            }
        }
        if let Some(region) = parts.next() {
            if region.len() == 2 && region.bytes().all(|b| b.is_ascii_alphabetic()) {
                packed |= pack(region) << REGION_SHIFT;
            } else if region.len() == 3 && region.bytes().all(|b| b.is_ascii_digit()) {
                packed |= region
                    .parse::<u32>()
                    .map_or(0, |n| (n << REGION_SHIFT) | DIGITS);
            }
        }
        let american = Self::EN.0 | (pack("us") << REGION_SHIFT);
        Some(if packed == american {
            Self::EN
        } else {
            Self(packed)
        })
    }

    /// 小文字の札（`en`、`de-ch`、`sr-latn`、`es-419`）。
    pub(crate) fn text(self) -> String {
        let mut out = String::new();
        unpack(self.0 & PRIMARY, &mut out);
        let script = ((self.0 & SCRIPT) >> SCRIPT_SHIFT) as usize;
        if let Some(script) = script.checked_sub(1).and_then(|at| SCRIPTS.get(at)) {
            out.push('-');
            out.push_str(script);
        }
        let region = (self.0 & (REGION & !DIGITS)) >> REGION_SHIFT;
        if self.0 & DIGITS != 0 {
            out.push_str(&format!("-{region:03}"));
        } else if region != 0 {
            out.push('-');
            unpack(region, &mut out);
        }
        out
    }

    fn primary(self) -> Self {
        Self(self.0 & PRIMARY)
    }

    /// 型を引く順の札。言語と文字体系と地域、言語と文字体系、言語と地域、言語。
    fn fallbacks(self) -> [Self; 4] {
        [
            self,
            Self(self.0 & !REGION),
            Self(self.0 & !SCRIPT),
            self.primary(),
        ]
    }
}

/// 語の言語から見た、当てる辞書の選び方。要素の指定に持つので、4 バイトに詰める。欧文の言語は
/// 札の値に 1 を足し、日本語・中国語・韓国語は札の使わない最上位のビットで表す。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct WordLang(NonZeroU32);

impl WordLang {
    /// 日本語・中国語・韓国語。中に出る ASCII の語は、英語として分ける。
    pub(crate) const CJK: Self = Self(NonZeroU32::MIN.saturating_add((1 << 31) - 1));
    /// 言語が分からない指定（`lang=""` など）。語を分けない。
    pub(crate) const UNKNOWN: Self = Self::latin(Tag(0));
    #[cfg(test)]
    pub(crate) const ENGLISH: Self = Self::latin(Tag::EN);

    /// 日本語・中国語・韓国語でない言語。辞書があれば語を分ける。
    const fn latin(tag: Tag) -> Self {
        Self(NonZeroU32::MIN.saturating_add(tag.0))
    }

    /// 欧文の言語の札。日本語・中国語・韓国語は `None`。
    pub(crate) fn tag(self) -> Option<Tag> {
        (self != Self::CJK).then(|| Tag(self.0.get() - 1))
    }

    /// 言語の札から選ぶ。言語を示さない札（空、`und` など）は `None`。
    pub(crate) fn of_tag(tag: &str) -> Option<Self> {
        use crate::font_order::HanForm;
        if HanForm::of_language(tag).is_some() {
            return Some(Self::CJK);
        }
        if !HanForm::names_other_language(tag) {
            return None;
        }
        Some(Tag::of(tag).map_or(Self::UNKNOWN, Self::latin))
    }

    /// 英語の辞書を引く言語か（地域は問わない）。
    pub(crate) fn is_english(self) -> bool {
        self.tag().is_some_and(|tag| tag.primary() == Tag::EN)
    }
}

/// 同梱する英語（米）の辞書。feature `hyphenation-en` が無ければ無い。
pub(crate) fn english() -> Option<&'static Patterns> {
    #[cfg(feature = "hyphenation-en")]
    {
        Some(&en_us::ENGLISH)
    }
    #[cfg(not(feature = "hyphenation-en"))]
    {
        None
    }
}

/// Hyphenation patterns of one language, for [`Engine::set_hyphenation`](crate::Engine::set_hyphenation).
///
/// Make one from TeX patterns with [`from_tex`](HyphenationPatterns::from_tex).
/// Cloning is cheap.
///
/// ```
/// use hayate_kumihan::HyphenationPatterns;
///
/// let patterns = HyphenationPatterns::from_tex("hy3ph he2n", "as-so-ciate")?;
/// let patterns = patterns.with_min_chars(2, 3);
/// # let _ = patterns;
/// # Ok::<(), hayate_kumihan::Error>(())
/// ```
#[derive(Clone)]
pub struct HyphenationPatterns {
    patterns: std::sync::Arc<Patterns>,
    /// 型と例外の語の文字列の控え。記録の鍵に使う。
    source: u64,
}

impl std::fmt::Debug for HyphenationPatterns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HyphenationPatterns")
            .field("min_before", &self.patterns.min_before)
            .field("min_after", &self.patterns.min_after)
            .finish_non_exhaustive()
    }
}

impl HyphenationPatterns {
    /// Make patterns from TeX hyphenation patterns (`.hy1p2h3`, separated by
    /// white space) and exception words (`as-so-ciate`), the contents of the
    /// `\patterns{…}` and `\hyphenation{…}` blocks of a TeX file. Text from a
    /// `%` to the end of its line is a comment. Patterns that contain `-` are
    /// ignored.
    ///
    /// A word keeps at least 2 characters before a break and 3 after it; change
    /// this with [`with_min_chars`](HyphenationPatterns::with_min_chars).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a pattern or exception that cannot be
    /// read (including the `^^` notation of TeX and patterns longer than 32
    /// characters), and [`ErrorKind::LimitExceeded`] if the two texts are larger
    /// than 2 MiB together, hold more than 200,000 patterns or need more than
    /// 500,000 nodes.
    pub fn from_tex(patterns: &str, exceptions: &str) -> Result<Self> {
        let read = Patterns::from_tex(patterns, exceptions)?;
        let mut h = crate::cache::KeyWriter::new();
        h.str(patterns);
        h.str(exceptions);
        Ok(Self {
            patterns: std::sync::Arc::new(read),
            source: h.finish(),
        })
    }

    /// The fewest characters left before and after a break, in place of 2 and
    /// 3. Patterns are made for one pair of values. `0` is taken as `1`. The
    /// book's `hyphenate-limit-chars` also applies, and the larger value wins.
    #[must_use]
    pub fn with_min_chars(mut self, before: usize, after: usize) -> Self {
        let patterns = std::sync::Arc::make_mut(&mut self.patterns);
        *patterns = std::mem::replace(patterns, Patterns::empty()).with_min_chars(before, after);
        self
    }

    /// 記録の鍵に入れる値。
    pub(crate) fn hash_into(&self, h: &mut crate::cache::KeyWriter) {
        h.u64(self.source);
        h.usize(self.patterns.min_before);
        h.usize(self.patterns.min_after);
    }
}

/// 載せた辞書の言語の数の上限。
const MAX_LANGUAGES: usize = 64;

/// アプリが載せた辞書の一式。何も載せていなければ、同梱の英語だけを引く。
#[derive(Debug, Clone, Default)]
pub(crate) struct Dictionaries(BTreeMap<Tag, HyphenationPatterns>);

impl Dictionaries {
    /// `language` の辞書を置き換えるか足す。
    pub(crate) fn insert(&mut self, language: &str, patterns: HyphenationPatterns) -> Result<()> {
        if crate::font_order::HanForm::of_language(language).is_some() {
            return Err(invalid(
                "Japanese, Chinese and Korean text is not split with a dictionary of its own",
            ));
        }
        let Some(tag) = Self::tag_of(language) else {
            return Err(invalid("the language tag names no language"));
        };
        if self.0.len() == MAX_LANGUAGES && !self.0.contains_key(&tag) {
            return Err(too_large("there are more than 64 languages with patterns"));
        }
        self.0.insert(tag, patterns);
        Ok(())
    }

    fn tag_of(language: &str) -> Option<Tag> {
        WordLang::of_tag(language)
            .and_then(WordLang::tag)
            .filter(|&tag| tag != Tag::default())
    }

    /// `language` の辞書を外す。載っていなければ `false`。
    pub(crate) fn remove(&mut self, language: &str) -> bool {
        Self::tag_of(language).is_some_and(|tag| self.0.remove(&tag).is_some())
    }

    /// `lang` の語に当てる型。札の細かい方から引く（[`Tag::fallbacks`]）。
    pub(crate) fn of(&self, lang: WordLang) -> Option<&Patterns> {
        let tag = lang.tag().unwrap_or(Tag::EN);
        tag.fallbacks()
            .iter()
            .find_map(|tag| self.0.get(tag))
            .map(|found| &*found.patterns)
            .or_else(|| (tag.primary() == Tag::EN).then(english).flatten())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 引ける言語の札を、字の順に並べる。
    pub(crate) fn languages(&self) -> Vec<String> {
        let mut tags: Vec<String> = self.0.keys().map(|tag| tag.text()).collect();
        if english().is_some() && !self.0.contains_key(&Tag::EN) {
            tags.push(Tag::EN.text());
        }
        tags.sort_unstable();
        tags
    }

    /// 記録の鍵に入れる値。何も載せていなければ書かない。
    pub(crate) fn hash_into(&self, h: &mut crate::cache::KeyWriter) {
        if self.is_empty() {
            return;
        }
        h.str("hyphenation-patterns");
        h.usize(self.0.len());
        for (tag, patterns) in &self.0 {
            h.str(&tag.text());
            patterns.hash_into(h);
        }
    }
}

/// 型の文字列と例外の語の文字列を合わせた大きさの上限。
const MAX_SOURCE_BYTES: usize = 2 * 1024 * 1024;
/// 型の数の上限。
const MAX_PATTERNS: usize = 200_000;
/// 木の節の数（根を含む）の上限。大きい言語の辞書の型は 10 万節ほどで、細工した型で
/// 木が入力の何倍にも膨らまないようにする。
const MAX_NODES: usize = 500_000;
/// 型 1 つの字の数（数字を除き、`.` を含む）の上限。
const MAX_PATTERN_CHARS: usize = 32;
/// 切る語の字の数の上限。これより長い語は、自動では切らない。
const MAX_WORD_CHARS: usize = 64;
/// 行末と次の行に残す字の数の既定（英語の型の決まり）。
const DEFAULT_MIN: (usize, usize) = (2, 3);

/// 木の節。子は `edges` の `first..first + count` にある（字の順に並ぶ）。
#[derive(Debug, Clone, Copy, Default)]
struct Node {
    first: u32,
    count: u32,
    /// この節で型が終わるとき、その型の数字の列は `values` の `value..value + value_len`。
    /// 型が終わらない節は `value_len` が 0。
    value: u32,
    value_len: u8,
}

/// 例外の語から、切れる位置（何字目の前か）への表。
#[derive(Debug, Clone)]
enum Exceptions {
    Read(HashMap<Box<[char]>, Box<[u8]>>),
    /// 同梱の辞書の表（語の字の順に並ぶ）。
    Bundled(&'static [(&'static [char], &'static [u8])]),
}

impl Exceptions {
    fn get(&self, word: &[char]) -> Option<&[u8]> {
        match self {
            Self::Read(words) => words.get(word).map(|points| &**points),
            Self::Bundled(words) => {
                let found = words.binary_search_by_key(&word, |entry| entry.0).ok()?;
                words.get(found).map(|entry| entry.1)
            }
        }
    }
}

/// 読んだ型の一式。
#[derive(Debug, Clone)]
pub(crate) struct Patterns {
    nodes: Cow<'static, [Node]>,
    edges: Cow<'static, [(char, u32)]>,
    values: Cow<'static, [u8]>,
    /// 型と例外の語に出る字。ここに無い字を含む語は切らない。
    alphabet: Cow<'static, [char]>,
    exceptions: Exceptions,
    min_before: usize,
    min_after: usize,
}

fn invalid(message: &'static str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

fn too_large(message: &'static str) -> Error {
    Error::new(ErrorKind::LimitExceeded, message)
}

/// 1 字が 1 字になる小文字への変換。字の数が変わる字（`İ` など）は `None`。
fn lower(c: char) -> Option<char> {
    let mut folded = c.to_lowercase();
    let first = folded.next()?;
    folded.next().is_none().then_some(first)
}

/// `%` から行の終わりまでの注を除いて、空白で区切る。
fn tokens(source: &str) -> impl Iterator<Item = &str> {
    source
        .lines()
        .flat_map(|line| line.split('%').next().unwrap_or("").split_whitespace())
}

/// `^^e9` のような、TeX の古い字の書き方。字として読むと字の集まりが崩れるので、断る。
fn refuse_caret_notation(token: &str) -> Result<()> {
    if token.contains("^^") {
        return Err(invalid("the `^^` notation of TeX is not read"));
    }
    Ok(())
}

/// 型を 1 つ読み、字の列と、字の前後の数字の列（字の数 + 1 個）にする。`-` を持つ型は
/// （複合語のつなぎを扱う型で、`-` を含まない語には当たらないので）`false` を返して使わない。
fn parse_pattern(token: &str, letters: &mut Vec<char>, digits: &mut Vec<u8>) -> Result<bool> {
    refuse_caret_notation(token)?;
    letters.clear();
    digits.clear();
    let mut digit = None;
    let mut hyphen = false;
    for c in token.chars() {
        if let Some(d) = c.to_digit(10) {
            if digit.is_some() {
                return Err(invalid("a hyphenation pattern has two digits in a row"));
            }
            digit = u8::try_from(d).ok();
            continue;
        }
        if letters.len() == MAX_PATTERN_CHARS {
            return Err(invalid(
                "a hyphenation pattern is longer than 32 characters",
            ));
        }
        if c.is_control() || matches!(c, '\\' | '{' | '}') {
            return Err(invalid("a hyphenation pattern holds a character it cannot"));
        }
        hyphen |= c == '-';
        let c = lower(c).ok_or_else(|| invalid("a hyphenation pattern cannot be lowercased"))?;
        letters.push(c);
        digits.push(digit.take().unwrap_or(0));
    }
    digits.push(digit.unwrap_or(0));
    if hyphen {
        return Ok(false);
    }
    if letters.iter().all(|&c| c == '.') {
        return Err(invalid("a hyphenation pattern has no letter"));
    }
    let inner = 1..letters.len().saturating_sub(1);
    if letters.get(inner).is_some_and(|mid| mid.contains(&'.')) {
        return Err(invalid("a hyphenation pattern has `.` inside"));
    }
    Ok(true)
}

/// 例外の語の字と、切れる位置（何字目の前か）。
type Exception = (Box<[char]>, Box<[u8]>);

/// 例外の語 1 つを読み、字の列と切れる位置にする。
fn parse_exception(token: &str) -> Result<Exception> {
    refuse_caret_notation(token)?;
    let mut letters = Vec::new();
    let mut points = Vec::new();
    for part in token.split('-') {
        if part.is_empty() {
            return Err(invalid("a hyphenation exception has an empty part"));
        }
        if !letters.is_empty() {
            // 上限の 64 字を超える語は下で断るので、位置は u8 に収まる。
            points.push(u8::try_from(letters.len()).unwrap_or(u8::MAX));
        }
        for c in part.chars() {
            if letters.len() == MAX_WORD_CHARS {
                return Err(invalid(
                    "a hyphenation exception is longer than 64 characters",
                ));
            }
            if c.is_control() || c.is_ascii_digit() || matches!(c, '.' | '\\' | '{' | '}') {
                return Err(invalid(
                    "a hyphenation exception holds a character it cannot",
                ));
            }
            letters.push(
                lower(c).ok_or_else(|| invalid("a hyphenation exception cannot be lowercased"))?,
            );
        }
    }
    Ok((letters.into(), points.into()))
}

/// `\name{` から次の `}` までの中身。注は除いてある前提。
fn block<'a>(source: &'a str, name: &str) -> Option<&'a str> {
    let start = source.find(name)? + name.len();
    let rest = source.get(start..)?.trim_start().strip_prefix('{')?;
    rest.get(..rest.find('}')?)
}

impl Patterns {
    /// 何も当たらない型。
    fn empty() -> Self {
        Self {
            nodes: Cow::Borrowed(&[]),
            edges: Cow::Borrowed(&[]),
            values: Cow::Borrowed(&[]),
            alphabet: Cow::Borrowed(&[]),
            exceptions: Exceptions::Bundled(&[]),
            min_before: DEFAULT_MIN.0,
            min_after: DEFAULT_MIN.1,
        }
    }

    /// `word` に切れ目が見つかりうるか。型の字に無い字を含む語は切らないので、型が ASCII だけなら、
    /// ASCII の英字の無い語は、辞書を引くまでもない。
    pub(crate) fn may_split(&self, word: &[char]) -> bool {
        self.alphabet.last().is_some_and(|c| !c.is_ascii())
            || word.iter().any(char::is_ascii_alphabetic)
    }

    /// 型（空白で区切った `.hy1p2h3` の並び）と、例外の語（`as-so-ciate` の形）から作る。
    /// どちらも `%` から行の終わりまでは注として読み飛ばす。`-` を持つ型は読み飛ばし、
    /// TeX の古い字の書き方（`^^e9` など）は読まずに誤り（[`ErrorKind::InvalidInput`]）にする。
    /// 端に残す字数は、英語の 2 字と 3 字（[`with_min_chars`](Self::with_min_chars) で変える）。
    pub(crate) fn from_tex(patterns: &str, exceptions: &str) -> Result<Self> {
        if patterns.len().saturating_add(exceptions.len()) > MAX_SOURCE_BYTES {
            return Err(too_large("hyphenation patterns are larger than 2 MiB"));
        }
        // いったん (親の節, 字) の順に並ぶ表に木を作り、あとで配列に詰める。
        let mut children: BTreeMap<(u32, char), u32> = BTreeMap::new();
        let mut nodes = vec![Node::default()];
        let mut values: Vec<u8> = Vec::new();
        let mut alphabet: Vec<char> = Vec::new();
        let mut letters = Vec::new();
        let mut digits = Vec::new();
        for (count, token) in tokens(patterns).enumerate() {
            if count == MAX_PATTERNS {
                return Err(too_large(
                    "there are more than 200,000 hyphenation patterns",
                ));
            }
            if !parse_pattern(token, &mut letters, &mut digits)? {
                continue;
            }
            let mut node = 0u32;
            for &c in &letters {
                // 節の数は入力のバイト数以下なので、u32 に収まる。
                let next = nodes.len() as u32;
                node = *children.entry((node, c)).or_insert(next);
                if node == next {
                    if nodes.len() == MAX_NODES {
                        return Err(too_large(
                            "hyphenation patterns need more than 500,000 nodes",
                        ));
                    }
                    nodes.push(Node::default());
                }
                if c != '.' {
                    alphabet.push(c);
                }
            }
            // 同じ型が重なれば、場所ごとに大きい方を取る。
            let Some(entry) = nodes.get_mut(node as usize) else {
                continue;
            };
            if entry.value_len == 0 {
                entry.value = values.len() as u32;
                entry.value_len = digits.len() as u8;
                values.extend_from_slice(&digits);
            } else if let Some(old) = values.get_mut(entry.value as usize..) {
                for (old, &new) in old.iter_mut().zip(&digits) {
                    *old = (*old).max(new);
                }
            }
        }
        let mut words = HashMap::new();
        for token in tokens(exceptions) {
            let (word, points) = parse_exception(token)?;
            alphabet.extend_from_slice(&word);
            words.insert(word, points);
        }
        let mut edges = Vec::with_capacity(children.len());
        for ((parent, c), child) in children {
            let Some(node) = nodes.get_mut(parent as usize) else {
                continue;
            };
            if node.count == 0 {
                node.first = edges.len() as u32;
            }
            node.count += 1;
            edges.push((c, child));
        }
        alphabet.sort_unstable();
        alphabet.dedup();
        alphabet.shrink_to_fit();
        nodes.shrink_to_fit();
        values.shrink_to_fit();
        Ok(Self {
            nodes: Cow::Owned(nodes),
            edges: Cow::Owned(edges),
            values: Cow::Owned(values),
            alphabet: Cow::Owned(alphabet),
            exceptions: Exceptions::Read(words),
            min_before: DEFAULT_MIN.0,
            min_after: DEFAULT_MIN.1,
        })
    }

    /// `\patterns{…}` と `\hyphenation{…}` を持つ TeX のファイルから作る。
    #[cfg_attr(not(any(test, fuzzing)), allow(dead_code))]
    pub(crate) fn from_tex_file(source: &str) -> Result<Self> {
        if source.len() > MAX_SOURCE_BYTES {
            return Err(too_large("hyphenation patterns are larger than 2 MiB"));
        }
        let bare: String = source
            .lines()
            .flat_map(|line| [line.split('%').next().unwrap_or(""), "\n"])
            .collect();
        let patterns = block(&bare, "\\patterns")
            .ok_or_else(|| invalid("the file has no `\\patterns{...}`"))?;
        Self::from_tex(patterns, block(&bare, "\\hyphenation").unwrap_or(""))
    }

    /// 行末に残す字数と、次の行に残す字数を変える。言語の型はこの値を前提に作られている。
    /// 0 は 1 と同じ（語の先頭の前や末尾の後では切らない）。2 つの和より短い語は切らない。
    pub(crate) fn with_min_chars(mut self, before: usize, after: usize) -> Self {
        self.min_before = before.max(1);
        self.min_after = after.max(1);
        self
    }

    fn child(&self, node: &Node, c: char) -> Option<&Node> {
        let first = node.first as usize;
        let edges = self.edges.get(first..first + node.count as usize)?;
        let found = edges.binary_search_by_key(&c, |edge| edge.0).ok()?;
        self.nodes.get(edges.get(found)?.1 as usize)
    }

    /// `word`（1 語）の切ってよい位置を `out` に足す。位置は、その字の前で切るという字の番号で、
    /// 小さい順に並ぶ。大文字と小文字は分けない。次の語は切らない: 64 字を超える語、型の字に
    /// 無い字（数字・空白・`'` など）を含む語、小文字にすると字の数が変わる字を含む語。
    /// 型は合成済みの字で書かれているので、分解した字（`e` と U+0301 の並びなど）を含む語も
    /// 切らない。
    pub(crate) fn points(&self, word: &[char], out: &mut Vec<usize>) {
        let len = word.len();
        if len > MAX_WORD_CHARS || len < self.min_before.saturating_add(self.min_after) {
            return;
        }
        // 前後の `.` を含む語。
        let mut dotted = ['.'; MAX_WORD_CHARS + 2];
        for (slot, &c) in dotted.iter_mut().skip(1).zip(word) {
            let Some(c) = lower(c) else {
                return;
            };
            if self.alphabet.binary_search(&c).is_err() {
                return;
            }
            *slot = c;
        }
        let Some(dotted) = dotted.get(..len + 2) else {
            return;
        };
        let allowed = self.min_before..=len - self.min_after;
        if let Some(points) = dotted.get(1..=len).and_then(|w| self.exceptions.get(w)) {
            out.extend(
                points
                    .iter()
                    .map(|&p| usize::from(p))
                    .filter(|p| allowed.contains(p)),
            );
            return;
        }
        // `scores[i]` は `dotted[i]` の前の場所。
        let mut scores = [0u8; MAX_WORD_CHARS + 3];
        for start in 0..dotted.len() {
            let Some(mut node) = self.nodes.first() else {
                return;
            };
            for &c in dotted.iter().skip(start) {
                let Some(next) = self.child(node, c) else {
                    break;
                };
                node = next;
                let first = node.value as usize;
                let Some(values) = self.values.get(first..first + usize::from(node.value_len))
                else {
                    break;
                };
                for (score, &value) in scores.iter_mut().skip(start).zip(values) {
                    *score = (*score).max(value);
                }
            }
        }
        // `word` の字 `p` の前は、`dotted` の字 `p + 1` の前。
        out.extend(allowed.filter(|&p| scores.get(p + 1).is_some_and(|s| s % 2 == 1)));
    }
}

/// fuzz の的の中身。型・例外・語を `\0` で区切り、TeX のファイルの読み方と、型からの読み方の両方を
/// 通して、切れ目が語の中に小さい順で並ぶことを確かめる。
#[cfg(fuzzing)]
pub(crate) fn fuzz(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    let mut parts = text.splitn(3, '\0');
    let patterns = parts.next().unwrap_or("");
    let exceptions = parts.next().unwrap_or("");
    let word: Vec<char> = parts.next().unwrap_or("").chars().collect();
    let read = [
        Patterns::from_tex(patterns, exceptions).ok(),
        Patterns::from_tex_file(&text).ok(),
    ];
    for patterns in read.iter().filter_map(Option::as_ref).chain(english()) {
        let mut points = Vec::new();
        patterns.points(&word, &mut points);
        assert!(points.windows(2).all(|w| w[0] < w[1]), "{points:?}");
        assert!(
            points.iter().all(|&p| p > 0 && p < word.len()),
            "{points:?}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `items` を 100 字ほどの行に詰める。
    fn lines(items: impl Iterator<Item = String>) -> String {
        let mut out = String::new();
        let mut line = String::from("   ");
        for item in items {
            if line.len() + item.len() + 2 > 100 {
                out.push_str(&line);
                out.push('\n');
                line = String::from("   ");
            }
            line.push(' ');
            line.push_str(&item);
            line.push(',');
        }
        if line.trim() != "" {
            out.push_str(&line);
            out.push('\n');
        }
        out
    }

    /// 型のファイルから、`hyphenate/en_us.rs` の中身を作る。
    fn generate(source: &str) -> String {
        let read = Patterns::from_tex_file(source).expect("the bundled patterns are read");
        let Exceptions::Read(words) = &read.exceptions else {
            unreachable!("a read dictionary has its own exceptions");
        };
        let mut words: Vec<_> = words.iter().collect();
        words.sort_unstable();
        let mut out = String::from(
            "//! テスト `the_bundled_dictionary_matches_its_source` が `data/hyph-en-us.tex` から作る。\n\
             //! 手で直さない。下は型のファイルの頭の表示。\n//!\n//! ```text\n",
        );
        for line in source
            .lines()
            .take_while(|l| l.starts_with('%') || l.is_empty())
        {
            out.push_str("//! ");
            out.push_str(line.trim_end());
            while out.ends_with(' ') {
                out.pop();
            }
            out.push('\n');
        }
        out.push_str(
            "//! ```\n\nuse std::borrow::Cow;\n\nuse super::{Exceptions, Node, Patterns};\n\n",
        );
        out.push_str(
            "const fn n(first: u32, count: u32, value: u32, value_len: u8) -> Node {\n    \
             Node {\n        first,\n        count,\n        value,\n        value_len,\n    }\n}\n\n",
        );
        out.push_str("#[rustfmt::skip]\nstatic NODES: &[Node] = &[\n");
        out.push_str(&lines(read.nodes.iter().map(|node| {
            format!(
                "n({},{},{},{})",
                node.first, node.count, node.value, node.value_len
            )
        })));
        out.push_str("];\n\n#[rustfmt::skip]\nstatic EDGES: &[(char, u32)] = &[\n");
        out.push_str(&lines(
            read.edges.iter().map(|(c, to)| format!("({c:?},{to})")),
        ));
        out.push_str("];\n\n#[rustfmt::skip]\nstatic VALUES: &[u8] = &[\n");
        out.push_str(&lines(read.values.iter().map(u8::to_string)));
        out.push_str("];\n\n#[rustfmt::skip]\nstatic ALPHABET: &[char] = &[\n");
        out.push_str(&lines(read.alphabet.iter().map(|c| format!("{c:?}"))));
        out.push_str("];\n\n#[rustfmt::skip]\nstatic EXCEPTIONS: &[(&[char], &[u8])] = &[\n");
        out.push_str(&lines(words.iter().map(|(word, points)| {
            format!("(&{:?},&{:?})", &word[..], &points[..]).replace(", ", ",")
        })));
        out.push_str(&format!(
            "];\n\npub(super) static ENGLISH: Patterns = Patterns {{\n    \
             nodes: Cow::Borrowed(NODES),\n    edges: Cow::Borrowed(EDGES),\n    \
             values: Cow::Borrowed(VALUES),\n    alphabet: Cow::Borrowed(ALPHABET),\n    \
             exceptions: Exceptions::Bundled(EXCEPTIONS),\n    min_before: {},\n    \
             min_after: {},\n}};\n",
            read.min_before, read.min_after
        ));
        out
    }

    #[test]
    fn the_bundled_dictionary_matches_its_source() {
        let generated = generate(EN_US_TEX);
        if std::env::var_os("KUMIHAN_WRITE_DICTIONARY").is_some() {
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/layout/hyphenate/en_us.rs");
            std::fs::write(path, &generated).expect("the dictionary source is written");
        }
        assert!(
            include_str!("hyphenate/en_us.rs") == generated,
            "run this test with KUMIHAN_WRITE_DICTIONARY=1 to rebuild hyphenate/en_us.rs"
        );
    }

    fn english() -> Patterns {
        Patterns::from_tex_file(EN_US_TEX).expect("the bundled patterns are read")
    }

    /// 切れ目に `-` を入れた語。
    fn split(patterns: &Patterns, word: &str) -> String {
        let chars: Vec<char> = word.chars().collect();
        let mut points = Vec::new();
        patterns.points(&chars, &mut points);
        let mut out = String::new();
        for (i, c) in chars.iter().enumerate() {
            if points.contains(&i) {
                out.push('-');
            }
            out.push(*c);
        }
        out
    }

    #[test]
    fn the_bundled_file_keeps_its_copyright_notice() {
        // 配られている物と 1 バイトも違わないようにする。
        assert_eq!(EN_US_TEX.len(), 34_128);
        assert!(EN_US_TEX.contains("Copyright (C) 1990, 2004, 2005 Gerard D.C. Kuiken"));
        assert!(EN_US_TEX.contains("are permitted in any medium without royalty provided"));
    }

    #[test]
    fn known_words_split_where_tex_splits_them() {
        let en = english();
        for expected in [
            "hy-phen-ation",
            "al-go-rithm",
            "com-puter",
            "dif-fer-ent",
            "in-ter-na-tion-al-iza-tion",
            "type-set-ting",
            "de-vel-op-ment",
            "won-der-ful",
        ] {
            assert_eq!(split(&en, &expected.replace('-', "")), expected);
        }
    }

    #[test]
    fn exception_words_split_only_where_the_list_says() {
        let en = english();
        assert_eq!(split(&en, "associate"), "as-so-ciate");
        assert_eq!(split(&en, "table"), "ta-ble");
        assert_eq!(split(&en, "project"), "project");
        assert_eq!(split(&en, "present"), "present");
        assert_eq!(split(&en, "reformation"), "ref-or-ma-tion");
    }

    #[test]
    fn two_letters_stay_before_a_break_and_three_after() {
        let en = english();
        let text = "a able about above acrobatic agony alone amuse arena eerie every ideal \
                    oboe omit onus open usual veto coded hooded added ending rated likely";
        for word in text.split_whitespace() {
            let chars: Vec<char> = word.chars().collect();
            let mut points = Vec::new();
            en.points(&chars, &mut points);
            for p in points {
                assert!(p >= 2 && chars.len() - p >= 3, "{word}: {p}");
            }
        }
        // 型が切れ目を言っていても、端に近すぎる所は使わない。
        let toy = Patterns::from_tex("a1b1c1d1e1f", "").unwrap();
        assert_eq!(split(&toy, "abcdef"), "ab-c-def");
        assert_eq!(split(&toy, "abcd"), "abcd");
    }

    #[test]
    fn capitals_split_like_small_letters() {
        let en = english();
        assert_eq!(split(&en, "Hyphenation"), "Hy-phen-ation");
        assert_eq!(split(&en, "HYPHENATION"), "HY-PHEN-ATION");
        assert_eq!(split(&en, "ASSOCIATE"), "AS-SO-CIATE");
        let upper = Patterns::from_tex("A1B1C1D1E1F", "XY-Z-ZY").unwrap();
        assert_eq!(split(&upper, "abcdef"), "ab-c-def");
        assert_eq!(split(&upper, "xyzzy"), "xy-zzy");
    }

    #[test]
    fn a_word_with_a_character_outside_the_patterns_is_not_split() {
        let en = english();
        for word in [
            "naïveté",
            "Mädchen",
            "hyphenation2",
            "don’t",
            "don't",
            "well-known",
            "two words",
            "hyphen.ation",
            "İstanbullular",
            "漢字漢字漢字",
            // `é` を分解した形。
            "de\u{301}veloppement",
        ] {
            assert_eq!(split(&en, word), word);
        }
    }

    #[test]
    fn letters_outside_ascii_split_when_the_patterns_have_them() {
        let patterns = Patterns::from_tex("é1t ü1b a1l m2m r2r", "äl-ter-älä").unwrap();
        assert_eq!(split(&patterns, "métal"), "mé-tal");
        assert_eq!(split(&patterns, "MÉTAL"), "MÉ-TAL");
        assert_eq!(split(&patterns, "trübel"), "trü-bel");
        assert_eq!(split(&patterns, "älterälä"), "äl-ter-älä");
        assert_eq!(split(&patterns, "ÄLTERÄLÄ"), "ÄL-TER-ÄLÄ");
    }

    #[test]
    fn a_sharp_s_and_its_capital_split_alike() {
        let patterns = Patterns::from_tex("a1ß s2t t2r r2a ß2e e2n", "").unwrap();
        assert_eq!(split(&patterns, "straßen"), "stra-ßen");
        assert_eq!(split(&patterns, "STRAẞEN"), "STRA-ẞEN");
    }

    #[test]
    fn the_letters_kept_at_the_ends_can_be_changed() {
        let toy = || Patterns::from_tex("a1b1c1d1e1f", "xy-zzy").unwrap();
        assert_eq!(split(&toy().with_min_chars(1, 1), "abcdef"), "a-b-c-d-e-f");
        assert_eq!(split(&toy().with_min_chars(0, 0), "abcdef"), "a-b-c-d-e-f");
        assert_eq!(split(&toy().with_min_chars(2, 2), "abcdef"), "ab-c-d-ef");
        assert_eq!(split(&toy().with_min_chars(3, 3), "abcdef"), "abc-def");
        assert_eq!(split(&toy().with_min_chars(3, 4), "abcdef"), "abcdef");
        // 例外の語も同じ範囲で切る。
        assert_eq!(split(&toy().with_min_chars(2, 3), "xyzzy"), "xy-zzy");
        assert_eq!(split(&toy().with_min_chars(3, 2), "xyzzy"), "xyzzy");
        for (before, after) in [(usize::MAX, 1), (1, usize::MAX), (100, 100)] {
            assert_eq!(
                split(&toy().with_min_chars(before, after), "abcdef"),
                "abcdef"
            );
            assert_eq!(split(&toy().with_min_chars(before, after), ""), "");
        }
    }

    #[test]
    fn a_pattern_with_a_hyphen_is_left_out() {
        let patterns = Patterns::from_tex("a1-b c1d 1-1 -", "").unwrap();
        // `-` を持つ型は、字の集まりにも切れ目にも入らない。
        assert_eq!(split(&patterns, "abcabc"), "abcabc");
        assert_eq!(*patterns.alphabet, ['c', 'd']);
        assert_eq!(split(&patterns, "cccdddd"), "ccc-dddd");
    }

    #[test]
    fn a_pattern_at_the_edge_of_a_word_applies_only_there() {
        let patterns = Patterns::from_tex(".ab1 1yz. c2c", "").unwrap();
        // 頭の型は語の頭でだけ効く。
        assert_eq!(split(&patterns, "abbaabbc"), "ab-baabbc");
        // 尾の型は語の尾でだけ効く（`yz` が尾にない語は切らない）。
        assert_eq!(split(&patterns, "cccayzc"), "cccayzc");
        assert_eq!(split(&patterns, "cccyzabc"), "cccyzabc");
        let patterns = Patterns::from_tex("1yza. c2c", "").unwrap();
        assert_eq!(split(&patterns, "cccyza"), "ccc-yza");
        assert_eq!(split(&patterns, "cccyzac"), "cccyzac");
    }

    #[test]
    fn a_word_over_the_length_limit_is_not_split() {
        let toy = Patterns::from_tex("a1a", "").unwrap();
        let mut points = Vec::new();
        toy.points(&['a'; MAX_WORD_CHARS], &mut points);
        assert_eq!(points.len(), MAX_WORD_CHARS - 4);
        points.clear();
        toy.points(&['a'; MAX_WORD_CHARS + 1], &mut points);
        assert!(points.is_empty());
    }

    #[test]
    fn broken_patterns_are_refused() {
        for bad in [
            "a12b", "123", "a.b", "..", "a{b", "a\\b", "a\u{7}b", "1İ", "^^e9", "a^^b",
        ] {
            let error = Patterns::from_tex(bad, "").expect_err(bad);
            assert_eq!(error.kind(), ErrorKind::InvalidInput, "{bad:?}");
        }
        for bad in ["-ab", "ab-", "a--b", "a1-b", "a.-b", "a^^e9-b"] {
            let error = Patterns::from_tex("a1b", bad).expect_err(bad);
            assert_eq!(error.kind(), ErrorKind::InvalidInput, "{bad:?}");
        }
        let long = "a".repeat(MAX_PATTERN_CHARS + 1);
        assert!(Patterns::from_tex(&long, "").is_err());
        assert!(Patterns::from_tex(&long[1..], "").is_ok());
        let long = "a".repeat(MAX_WORD_CHARS + 1);
        assert!(Patterns::from_tex("", &long).is_err());
        assert!(Patterns::from_tex("", &long[1..]).is_ok());
        assert!(Patterns::from_tex_file("no block").is_err());
        assert!(Patterns::from_tex_file("\\patterns{a1b").is_err());
        assert!(Patterns::from_tex_file("% \\patterns{a1b}").is_err());
        assert!(Patterns::from_tex_file("\\patterns{a1b}").is_ok());
    }

    #[test]
    fn the_size_and_the_number_of_patterns_are_limited() {
        let big = " ".repeat(MAX_SOURCE_BYTES + 1);
        for error in [
            Patterns::from_tex(&big, "").expect_err("patterns"),
            Patterns::from_tex("", &big).expect_err("exceptions"),
            Patterns::from_tex_file(&big).expect_err("file"),
        ] {
            assert_eq!(error.kind(), ErrorKind::LimitExceeded);
        }
        let many = "a1b ".repeat(MAX_PATTERNS);
        assert!(Patterns::from_tex(&many, "").is_ok());
        let error = Patterns::from_tex(&(many + "a1b"), "").expect_err("too many");
        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
    }

    /// `i` を 26 進の字にした、ほかと重ならない 6 字の並び。
    fn letters_of(mut i: usize) -> String {
        (0..6)
            .map(|_| {
                let c = char::from(b'a' + (i % 26) as u8);
                i /= 26;
                c
            })
            .collect()
    }

    #[test]
    fn reading_patterns_and_exceptions_takes_time_proportional_to_their_size() {
        use crate::test_scaling::{assert_not_quadratic, Stopwatch};
        assert_not_quadratic("切れ目の型を読む", 20_000, |n| {
            let patterns: String = (0..n).map(|i| format!("{}1a ", letters_of(i))).collect();
            let start = Stopwatch::start();
            std::hint::black_box(Patterns::from_tex(&patterns, "").unwrap());
            start.elapsed()
        });
        assert_not_quadratic("例外の語を読む", 20_000, |n| {
            let words: String = (0..n).map(|i| format!("{}-ab ", letters_of(i))).collect();
            let start = Stopwatch::start();
            std::hint::black_box(Patterns::from_tex("", &words).unwrap());
            start.elapsed()
        });
    }

    #[test]
    fn the_number_of_nodes_is_limited() {
        // 先頭の字が違う 32 字の型は、型ごとに 32 節を使う。
        let distinct = |count: usize| -> String {
            (0..count)
                .map(|i| format!("{}{}a1a ", letters_of(i), "b".repeat(23)))
                .collect()
        };
        assert!(Patterns::from_tex(&distinct(10_000), "").is_ok());
        let error = Patterns::from_tex(&distinct(MAX_NODES / 20), "").expect_err("too many");
        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
        // 同じ型を並べても節は増えない。
        assert!(Patterns::from_tex(&"abcdefgh1a ".repeat(50_000), "").is_ok());
    }

    #[test]
    fn comments_and_line_breaks_separate_patterns() {
        let patterns = Patterns::from_tex("a1b % c1d\n\te1f", "g-h % i-j").unwrap();
        assert_eq!(split(&patterns, "zzabzz"), "zzabzz");
        assert_eq!(*patterns.alphabet, ['a', 'b', 'e', 'f', 'g', 'h']);
    }

    #[test]
    fn a_word_outside_the_pattern_letters_is_not_looked_up() {
        let chars = |word: &str| word.chars().collect::<Vec<_>>();
        let latin = Patterns::from_tex(".a1b .c1d", "").unwrap();
        assert!(latin.may_split(&chars("мир-abc")));
        assert!(!latin.may_split(&chars("мир")));
        let cyrillic = Patterns::from_tex(".м1и1р", "").unwrap();
        assert!(cyrillic.may_split(&chars("мир")));
    }
}
