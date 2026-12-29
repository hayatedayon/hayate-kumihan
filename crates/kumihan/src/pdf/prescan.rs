//! 全部開く前に、lopdf が解いた後に持つ大きさを、物を作らずに字句から見積もる。
//!
//! ファイルを先頭から 1 回なめる。ストリームの中身は読み飛ばし、オブジェクトストリーム
//! （`First` と `N` を持つストリーム）だけは展開して、番号の表が指す物を数える。
//!
//! 相互参照表はたどらない。表が飛ばした所（ストリームや字の列の中など）を指すファイルと、
//! 暗号化されたファイルには、この上限は効かない。

use lopdf::{Object, Stream};
use std::borrow::Cow;
use std::io::Read;
use std::mem::size_of;

use crate::error::{Error, Result};
use crate::pdf_parse::{self, Budget};

/// 解いた物の大きさの上限。ストリームの中身は入れない。
const MAX_PARSED: usize = 256 * 1024 * 1024;
/// オブジェクトストリーム 1 つの展開の上限。lopdf の解析にも同じ値を渡す。
pub(crate) const MAX_OBJECT_STREAM: usize = 16 * 1024 * 1024;
/// オブジェクトストリームの展開の合計の上限。
const MAX_OBJECT_STREAMS: usize = 128 * 1024 * 1024;

const VALUE: usize = size_of::<Object>();
/// 辞書 1 つの分と、項目 1 つの分。項目の入れ物は倍々に伸びるので、項目（ハッシュ、鍵、値、
/// 番号の表）の 2 つ分を取る。
const DICTIONARY: usize = 384;
const ENTRY: usize = 2 * (VALUE + 48);
/// 配列が最初に取る要素の数。
const FIRST_ITEMS: usize = 4;
/// 字の列と名前が最初に取るバイト数。
const FIRST_BYTES: usize = 8;
/// 取り消しを確かめる間隔（なめたバイト数）。
const CHECK_EVERY: usize = 64 * 1024;
/// 入力 1 バイトで見積もりに足される量の最大。`[` 1 つが、自分の最初の要素の分と、外の配列が
/// 伸びる 2 要素の分を足す。ほかの字句はこれより少ない。
const MOST_PER_BYTE: usize = (FIRST_ITEMS + 2) * VALUE;
/// オブジェクトストリームが無くこの長さまでのファイルは、なめても上限を超えないので、なめない。
const SMALL_FILE: usize = MAX_PARSED / MOST_PER_BYTE;
/// lopdf が読む入れ子の深さ。これより深い所は積まずに数だけ覚える。
const MAX_DEPTH: usize = 100;
/// 長さを読めないオブジェクトストリームで、`endstream` を順に試す回数の上限。
const MAX_TRIES: usize = 8;
/// 試し直しも含めた、展開する量の合計の上限。
const MAX_INFLATED: usize = 4 * MAX_OBJECT_STREAMS;
/// 束の中の物 1 つが、番号ごとの控えに取る分。
const MEMBER: usize = VALUE + 32;
/// 束の番号の表が同じ所を何度も指す時に、なめ直してよい量。中身の長さの倍数と、下駄。
const RESCAN: usize = 4;
const RESCAN_FLOOR: usize = 64 * 1024;
/// 束の辞書の、最初の物の位置の鍵。
const FIRST: &[u8] = b"First";

/// 1 バイトずつ足していく字の列と名前が取るバイト数。
fn held(length: usize) -> usize {
    match length {
        0 => 0,
        // 断片ごとに伸びる入れ物は、長さの 2 倍まで取る。
        _ => length.saturating_mul(2).max(FIRST_BYTES),
    }
}

/// 上限を超えるファイルは、`LimitExceeded` にする。
pub(crate) fn check(bytes: &[u8]) -> Result<()> {
    crate::cancel::check()?;
    if bytes.len() <= SMALL_FILE && !may_hold_object_stream(bytes) {
        return Ok(());
    }
    estimate(bytes, MAX_PARSED).map(drop)
}

/// `#xx` を解いた名前。
fn decoded(name: &[u8]) -> Cow<'_, [u8]> {
    if !name.contains(&b'#') {
        return Cow::Borrowed(name);
    }
    let digit = |byte: Option<&u8>| byte.and_then(|&byte| char::from(byte).to_digit(16));
    let mut out = Vec::with_capacity(name.len());
    let mut at = 0;
    while let Some(&byte) = name.get(at) {
        match (byte, digit(name.get(at + 1)), digit(name.get(at + 2))) {
            (b'#', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            _ => {
                out.push(byte);
                at += 1;
            }
        }
    }
    Cow::Owned(out)
}

/// `bytes` のうち `byte` がある位置を、前から順に `take` に渡し、`true` が返ればそこでやめる。
fn any_at(bytes: &[u8], byte: u8, mut take: impl FnMut(usize) -> bool) -> bool {
    use std::io::BufRead as _;
    let mut rest = bytes;
    loop {
        // 読み飛ばしは 1 バイトずつでなく、まとめて探す。
        let read = rest.skip_until(byte).unwrap_or(0);
        let at = bytes.len() - rest.len();
        if read == 0 || bytes.get(at.wrapping_sub(1)) != Some(&byte) {
            return false;
        }
        if take(at - 1) {
            return true;
        }
    }
}

/// オブジェクトストリームとして解かれうる物があるか。解くには辞書に、参照でない `First` が
/// 要る。名前は `#xx` で書いた形も見る。
fn may_hold_object_stream(bytes: &[u8]) -> bool {
    // 5 文字を全部 `#xx` で書いた長さ。
    const LONGEST: usize = FIRST.len() * 3;
    // PDF の構文にまれな字を手がかりにする。
    any_at(bytes, b'F', |at| {
        at > 0
            && bytes[at - 1] == b'/'
            && bytes[at..].starts_with(FIRST)
            && !bytes.get(at + FIRST.len()).is_some_and(|&b| is_regular(b))
            && !is_reference(&bytes[at + FIRST.len()..])
    }) || any_at(bytes, b'#', |at| {
        // `#` の手前で、名前の始まりの `/` を探す。
        let from = at.saturating_sub(LONGEST);
        let Some(start) = bytes[from..at]
            .iter()
            .rposition(|&byte| !is_regular(byte))
            .map(|found| from + found)
            .filter(|&found| bytes[found] == b'/')
        else {
            return false;
        };
        let name = &bytes[start + 1..];
        let length = name
            .iter()
            .take(LONGEST + 1)
            .take_while(|&&byte| is_regular(byte))
            .count();
        *decoded(&name[..length]) == *FIRST
    })
}

/// しおりの `First` は参照（`12 0 R`）で、束の `First` は整数なので、参照なら束でない。
/// 読み方に迷う並びは、参照と見なさない。
fn is_reference(rest: &[u8]) -> bool {
    let mut rest = rest;
    let mut skip = |wanted: fn(&u8) -> bool| {
        let count = rest
            .iter()
            .take(32)
            .take_while(|&byte| wanted(byte))
            .count();
        rest = &rest[count..];
        count > 0
    };
    let space: fn(&u8) -> bool = |&byte| is_space(byte);
    let digit: fn(&u8) -> bool = u8::is_ascii_digit;
    skip(space);
    let numbers = skip(digit) && skip(space) && skip(digit) && skip(space);
    numbers && rest.first() == Some(&b'R') && !rest.get(1).is_some_and(|&b| is_regular(b))
}

/// 見積もり（バイト）と、展開したオブジェクトストリームの合計。
fn estimate(bytes: &[u8], limit: usize) -> Result<(usize, usize)> {
    let mut scan = Scan {
        parsed: 0,
        limit,
        unpacked: 0,
        inflated: 0,
        frames: Vec::new(),
        deep: 0,
    };
    scan.run(bytes, false)?;
    Ok((scan.parsed, scan.unpacked))
}

/// 開いている配列か辞書。
struct Frame {
    dictionary: bool,
    /// 配列の要素の数。辞書では項目の数。
    count: usize,
    /// 配列が取った要素の数。
    room: usize,
    /// 辞書で、次に来るのが鍵。
    key: bool,
}

/// 一番外の辞書について覚えること。
#[derive(Default)]
struct Head {
    start: usize,
    end: usize,
    name: Name,
    length: Option<usize>,
    /// lopdf が束として解くのに要る鍵。
    has_first: bool,
    has_n: bool,
}

/// 一番外の辞書で、直前に読んだ鍵。
#[derive(Default, Clone, Copy, PartialEq)]
enum Name {
    #[default]
    Other,
    Length,
    First,
    N,
}

struct Scan {
    parsed: usize,
    limit: usize,
    unpacked: usize,
    /// 試し直しも含めて展開した量。
    inflated: usize,
    frames: Vec<Frame>,
    /// `MAX_DEPTH` を超えて開いた数。
    deep: usize,
}

const REGULAR: u8 = 0;
const SPACE: u8 = 1;
const DELIMITER: u8 = 2;

/// バイトごとの種類。1 バイトごとに引くので、表にする。
static CLASS: [u8; 256] = {
    let mut class = [REGULAR; 256];
    let spaces = b" \t\n\r\0\x0c";
    let mut i = 0;
    while i < spaces.len() {
        class[spaces[i] as usize] = SPACE;
        i += 1;
    }
    let delimiters = b"()<>[]{}/%";
    let mut i = 0;
    while i < delimiters.len() {
        class[delimiters[i] as usize] = DELIMITER;
        i += 1;
    }
    class
};

fn is_space(byte: u8) -> bool {
    CLASS[usize::from(byte)] == SPACE
}

fn is_regular(byte: u8) -> bool {
    CLASS[usize::from(byte)] == REGULAR
}

/// `at` より後で、`bytes` の `word` が最初に始まる所。
fn find(bytes: &[u8], mut at: usize, word: &[u8]) -> Option<usize> {
    let first = *word.first()?;
    loop {
        at += bytes.get(at..)?.iter().position(|&byte| byte == first)?;
        if bytes[at..].starts_with(word) {
            return Some(at);
        }
        at += 1;
    }
}

impl Scan {
    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.parsed = self.parsed.saturating_add(bytes);
        if self.parsed > self.limit {
            return Err(Error::limit_exceeded("pdf parsed objects"));
        }
        Ok(())
    }

    /// 値を 1 つ読み始める。配列の中なら要素を数える。
    fn value(&mut self) -> Result<()> {
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        if frame.dictionary {
            frame.key = true;
            return Ok(());
        }
        frame.count += 1;
        if frame.count <= frame.room {
            return Ok(());
        }
        let more = frame.room.max(FIRST_ITEMS);
        frame.room += more;
        self.charge(more * VALUE)
    }

    /// `1 0 R` は 3 つの字句で 1 つの値なので、番号を 2 つ数えた分を 1 つに戻す。
    fn reference(&mut self) {
        if let Some(frame) = self.frames.last_mut() {
            if !frame.dictionary {
                frame.count = frame.count.saturating_sub(1);
            }
        }
    }

    /// 配列か辞書を開く。
    fn open(&mut self, frame: Frame) {
        if self.frames.len() < MAX_DEPTH {
            self.frames.push(frame);
        } else {
            self.deep += 1;
        }
    }

    /// `bytes` をなめる。`member` はオブジェクトストリームの中の物で、値を 1 つ読んだ所で
    /// やめる。なめ終えた所を返す。
    fn run(&mut self, bytes: &[u8], member: bool) -> Result<usize> {
        let mut head = Head::default();
        let mut at = 0;
        let mut checked = 0;
        // 一度 `endstream` が見つからなければ、後ろにも無いので探さない。
        let mut no_end = false;
        // 直前の字句が `obj` で、次の字句がその物の値。
        let mut after_obj = false;
        self.frames.clear();
        self.deep = 0;
        while let Some(&byte) = bytes.get(at) {
            // 空白は、ほかの判定より先に飛ばす。
            if is_space(byte) {
                at += 1;
                continue;
            }
            if at >= checked {
                crate::cancel::check()?;
                checked = at + CHECK_EVERY;
            }
            let top = self.frames.is_empty();
            let whole = !top || after_obj || member;
            match byte {
                b'%' => {
                    at += bytes[at..]
                        .iter()
                        .position(|&byte| matches!(byte, b'\r' | b'\n'))
                        .unwrap_or(bytes.len() - at);
                }
                b'<' if bytes.get(at + 1) == Some(&b'<') => {
                    if top {
                        head = Head {
                            start: at,
                            ..Head::default()
                        };
                    }
                    self.value()?;
                    self.open(Frame {
                        dictionary: true,
                        count: 0,
                        room: 0,
                        key: true,
                    });
                    self.charge(0)?;
                    after_obj = false;
                    at += 2;
                }
                b'>' if bytes.get(at + 1) == Some(&b'>') => {
                    at += 2;
                    if self.deep > 0 {
                        self.deep -= 1;
                    } else if self.frames.last().is_some_and(|frame| frame.dictionary) {
                        self.frames.pop();
                        if self.frames.is_empty() {
                            head.end = at;
                        }
                    }
                }
                b'[' => {
                    self.value()?;
                    // 空でない配列は、最初に 4 要素分を取る。入れ子だけで深くする形も
                    // 数に入るよう、開いた時に引く。
                    self.charge(FIRST_ITEMS * VALUE)?;
                    self.open(Frame {
                        dictionary: false,
                        count: 0,
                        room: FIRST_ITEMS,
                        key: false,
                    });
                    after_obj = false;
                    at += 1;
                }
                b']' => {
                    at += 1;
                    if self.deep > 0 {
                        self.deep -= 1;
                    } else if self.frames.last().is_some_and(|frame| !frame.dictionary) {
                        self.frames.pop();
                    }
                }
                b'(' if whole => {
                    let start = at;
                    let mut depth = 0usize;
                    while let Some(&byte) = bytes.get(at) {
                        match byte {
                            b'\\' => at += 1,
                            b'(' => depth += 1,
                            b')' => depth -= 1,
                            _ => {}
                        }
                        at += 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    self.value()?;
                    self.charge(held(at.min(bytes.len()) - start))?;
                    after_obj = false;
                }
                b'<' if whole => {
                    let length = bytes[at..]
                        .iter()
                        .position(|&byte| byte == b'>')
                        .map_or(bytes.len() - at, |found| found + 1);
                    at += length;
                    self.value()?;
                    self.charge(held(length / 2))?;
                    after_obj = false;
                }
                b'/' => {
                    let length = bytes[at + 1..]
                        .iter()
                        .take_while(|&&byte| is_regular(byte))
                        .count();
                    let name = &bytes[at + 1..at + 1 + length];
                    at += 1 + length;
                    let depth = self.frames.len();
                    match self.frames.last_mut() {
                        Some(frame) if frame.dictionary && frame.key => {
                            frame.key = false;
                            let first = frame.count == 0;
                            frame.count += 1;
                            if depth == 1 {
                                // 鍵の頭の字が合う名前だけ、`#xx` を解いて比べる。
                                head.name = match name.first() {
                                    Some(b'L' | b'F' | b'N' | b'#') => match &*decoded(name) {
                                        b"Length" => Name::Length,
                                        b"First" => Name::First,
                                        b"N" => Name::N,
                                        _ => Name::Other,
                                    },
                                    _ => Name::Other,
                                };
                                head.has_first |= head.name == Name::First;
                                head.has_n |= head.name == Name::N;
                            }
                            let dictionary = if first { DICTIONARY } else { 0 };
                            self.charge(dictionary + ENTRY + held(length))?;
                        }
                        _ => {
                            if whole {
                                self.value()?;
                                self.charge(held(length))?;
                                after_obj = false;
                            }
                        }
                    }
                }
                _ if !is_regular(byte) => at += 1,
                _ => {
                    let length = bytes[at..]
                        .iter()
                        .take_while(|&&byte| is_regular(byte))
                        .count();
                    let word = &bytes[at..at + length];
                    at += length;
                    match word {
                        b"obj" if !member => {
                            // 前の物が閉じていなくても、ここから新しい物。
                            self.frames.clear();
                            self.charge(VALUE)?;
                            head = Head::default();
                            after_obj = true;
                        }
                        b"R" => {
                            self.reference();
                            if self.frames.len() == 1 && head.name == Name::Length {
                                head.length = None;
                            }
                        }
                        // 束の中の物はストリームを持てないので、中では読まない。
                        b"stream" if !member && top && head.end > head.start => {
                            after_obj = false;
                            at = self.stream(bytes, at, &head, &mut no_end)?;
                            head = Head::default();
                        }
                        _ => {
                            // 辞書の鍵の所に来た語は、参照の番号の続き。
                            let skipped = self
                                .frames
                                .last()
                                .is_some_and(|frame| frame.dictionary && frame.key);
                            if !skipped {
                                if self.frames.len() == 1 && head.name == Name::Length {
                                    head.length = std::str::from_utf8(word)
                                        .ok()
                                        .and_then(|word| word.parse().ok());
                                }
                                self.value()?;
                                after_obj = false;
                            }
                        }
                    }
                }
            }
            if member && byte != b'%' && self.frames.is_empty() && self.deep == 0 {
                break;
            }
        }
        Ok(at.min(bytes.len()))
    }

    /// `stream` の語の後ろの `at` から、中身の次の所を返す。
    fn stream(
        &mut self,
        bytes: &[u8],
        mut at: usize,
        head: &Head,
        no_end: &mut bool,
    ) -> Result<usize> {
        while matches!(bytes.get(at), Some(b' ' | b'\t')) {
            at += 1;
        }
        at += usize::from(bytes.get(at) == Some(&b'\r'));
        at += usize::from(bytes.get(at) == Some(&b'\n'));
        let start = at;
        // 書かれた長さの先に `endstream` があれば、長さのとおり。
        let stated = head.length.and_then(|length| {
            let end = start.checked_add(length)?;
            let rest = bytes.get(end..)?;
            let blanks = rest.iter().take(4).take_while(|&&b| is_space(b)).count();
            rest[blanks..].starts_with(b"endstream").then_some(end)
        });
        let end = match stated {
            Some(end) => Some(end),
            None if *no_end => None,
            None => {
                let found = find(bytes, start, b"endstream");
                *no_end = found.is_none();
                found
            }
        };
        // 終わりが分からなければ、中身も字句としてなめる（数は多くなる側）。
        let Some(end) = end else {
            return Ok(start);
        };
        // lopdf は、相互参照ストリームが束として指すストリームを、型を見ずに展開する。
        // 解くには `First` と `N` が要る。
        if head.has_first && head.has_n {
            let dictionary = &bytes[head.start..head.end];
            self.object_stream(dictionary, bytes, start, end, stated.is_some())?;
        }
        Ok(end)
    }

    /// `start` から始まる中身を展開して、中の物を数える。`end` は切った所で、`exact` は
    /// 書かれた長さのとおりに切れたこと。
    fn object_stream(
        &mut self,
        dictionary: &[u8],
        bytes: &[u8],
        start: usize,
        end: usize,
        exact: bool,
    ) -> Result<()> {
        let mut budget = Budget {
            held: MAX_PARSED,
            scanned: MAX_PARSED,
            unchecked: 0,
        };
        // 束の印があるのに読めない辞書は、展開の上限いっぱいとして数える。
        let Ok(Object::Dictionary(dictionary)) = pdf_parse::direct(dictionary, &mut budget) else {
            return self.hold(MAX_OBJECT_STREAM);
        };
        let Ok(Ok(first)) = dictionary
            .get(b"First")
            .and_then(Object::as_i64)
            .map(usize::try_from)
        else {
            return Ok(());
        };
        if dictionary.get(b"N").and_then(Object::as_i64).is_err() {
            return Ok(());
        }
        let mut stream = Stream::new(dictionary, Vec::new());
        if stream.filters().map_or(true, |filters| filters.is_empty()) {
            // 展開が要らなければ、写さずに読む。切った所が正しいか分からない時は、表が
            // 指す物を後ろの方まで読む。
            let length = end - start;
            self.hold(length)?;
            let reach = if exact {
                end
            } else {
                bytes.len().min(start + MAX_OBJECT_STREAM)
            };
            return self.members(&bytes[start..reach], first);
        }
        // 長さが分からなければ、圧縮の終わりか壊れた所に着くまで後ろの `endstream` も順に
        // 試して、一番多く出た物を数える。lopdf は途中で切れた圧縮も出た分まで返すので、
        // 展開できたことは終わりの印にならない。
        let mut best = Vec::new();
        let mut most = 0;
        let mut end = Some(end);
        let mut tries = 0;
        while let Some(at) = end {
            stream.content = bytes[start..at].to_vec();
            let (content, size) = self.inflate(&stream)?;
            most = most.max(size);
            if content.len() > best.len() {
                best = content;
            }
            tries += 1;
            if exact || settled(&stream) {
                break;
            }
            end = find(bytes, at + 1, b"endstream");
            if end.is_some() && tries == MAX_TRIES {
                return Err(Error::limit_exceeded("pdf object stream bytes"));
            }
        }
        self.hold(most)?;
        self.members(&best, first)
    }

    /// 展開した中身と、展開した量。失敗した時は中身が空で、失敗までに出た量を返す。
    fn inflate(&mut self, stream: &Stream) -> Result<(Vec<u8>, usize)> {
        crate::cancel::check()?;
        let (content, size) = match stream.get_plain_content_with_limit(MAX_OBJECT_STREAM) {
            Ok(content) => {
                let size = content.len();
                (content, size)
            }
            Err(lopdf::Error::Decompress(lopdf::DecompressError::MemoryLimitExceeded {
                ..
            })) => return Err(Error::limit_exceeded("pdf object stream bytes")),
            Err(_) => (Vec::new(), produced(stream)),
        };
        self.inflated = self.inflated.saturating_add(size);
        if self.inflated > MAX_INFLATED {
            return Err(Error::limit_exceeded("pdf object stream bytes"));
        }
        Ok((content, size))
    }

    /// 束 1 つの展開の量を、合計に足す。
    fn hold(&mut self, size: usize) -> Result<()> {
        self.unpacked = self.unpacked.saturating_add(size);
        if size > MAX_OBJECT_STREAM || self.unpacked > MAX_OBJECT_STREAMS {
            return Err(Error::limit_exceeded("pdf object stream bytes"));
        }
        Ok(())
    }

    /// 頭の番号と位置の組を lopdf と同じに読み、組ごとに、その位置の物を 1 つ数える。
    fn members(&mut self, content: &[u8], first: usize) -> Result<()> {
        let Some(Ok(index)) = content.get(..first).map(std::str::from_utf8) else {
            return Ok(());
        };
        let mut numbers = index
            .split(['\r', '\n'])
            .flat_map(|line| {
                line.split('%')
                    .next()
                    .unwrap_or_default()
                    .split_whitespace()
            })
            .map(|number| number.parse::<u32>().ok());
        let frames = std::mem::take(&mut self.frames);
        let deep = self.deep;
        let mut room = content.len().saturating_mul(RESCAN) + RESCAN_FLOOR;
        while let (Some(id), Some(offset)) = (numbers.next(), numbers.next()) {
            let (Some(_), Some(offset)) = (id, offset) else {
                continue;
            };
            let Some(object) = first
                .checked_add(offset as usize)
                .and_then(|at| content.get(at..))
                .filter(|object| !object.is_empty())
            else {
                continue;
            };
            self.charge(MEMBER)?;
            let read = self.run(object, true)?;
            room = room
                .checked_sub(read)
                .ok_or_else(|| Error::limit_exceeded("pdf object stream bytes"))?;
        }
        self.frames = frames;
        self.deep = deep;
        Ok(())
    }
}

/// 後ろを足して切り直しても、展開の結果が変わらないか。圧縮の終わりに着いたか、壊れた所に
/// 当たった時。`FlateDecode` で始まらない物は分からないので `false`。
fn settled(stream: &Stream) -> bool {
    use flate2::{Decompress, FlushDecompress, Status};
    let first = stream
        .filters()
        .ok()
        .and_then(|filters| filters.first().copied());
    if !matches!(first, Some(b"FlateDecode" | b"Fl")) {
        return false;
    }
    // 出た量と、入力の終わりより手前で止まるかを返す。
    let run = |zlib: bool, data: &[u8]| {
        let mut decompress = Decompress::new(zlib);
        let mut chunk = [0; 8192];
        loop {
            let (read, written) = (decompress.total_in(), decompress.total_out());
            let rest = data.get(read as usize..).unwrap_or_default();
            match decompress.decompress(rest, &mut chunk, FlushDecompress::None) {
                Ok(Status::StreamEnd) | Err(_) => return (decompress.total_out(), true),
                Ok(_) => {}
            }
            let stuck = (read, written) == (decompress.total_in(), decompress.total_out());
            if stuck || decompress.total_out() > MAX_OBJECT_STREAM as u64 {
                return (decompress.total_out(), !stuck);
            }
        }
    };
    let data = stream.content.as_slice();
    match run(true, data) {
        // lopdf と同じに、何も出ずに壊れていれば生の deflate として見る。
        (0, true) => run(false, data.get(2..).unwrap_or_default()).1,
        (_, settled) => settled,
    }
}

/// 展開に失敗した中身が、失敗までに出した量。
fn produced(stream: &Stream) -> usize {
    let count = |reader: &mut dyn Read| {
        let mut chunk = [0; 8192];
        let mut total = 0;
        while total <= MAX_OBJECT_STREAM {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(read) => total += read,
            }
        }
        total.min(MAX_OBJECT_STREAM)
    };
    let data = stream.content.as_slice();
    match stream
        .filters()
        .ok()
        .and_then(|filters| filters.first().copied())
    {
        Some(b"FlateDecode" | b"Fl") => match count(&mut flate2::read::ZlibDecoder::new(data)) {
            // lopdf と同じに、何も出なければ生の deflate として読み直す。
            0 => count(&mut flate2::read::DeflateDecoder::new(
                data.get(2..).unwrap_or_default(),
            )),
            total => total,
        },
        // ほかの形は、伸びても数倍まで。
        _ => data.len().saturating_mul(4).min(MAX_OBJECT_STREAM),
    }
}

#[cfg(test)]
mod tests;
