//! 全部開く前に、lopdf が解いた後に持つ大きさを、物を作らずに字句から見積もる。
//!
//! ファイルを先頭から 1 回なめる。ストリームの中身は読み飛ばし、オブジェクトストリーム
//! （`First` と `N` を持つストリーム）だけは展開して、番号の表が指す物を数える。
//!
//! 相互参照表はたどらない。表はどの位置も指せるので、なめた時に物の頭と見なかった
//! `番号 世代 obj`（ストリームや字の列の中など）も、全部もう一度数える。暗号化された
//! ファイルの束は、平文の読みと鍵の読みの両方で数える。鍵が 1 つに決まらないファイルは、
//! 束があれば開かない。

use lopdf::{encryption, Dictionary, Document, EncryptionState, Object, Stream};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::Read;
use std::mem::size_of;

use crate::error::{Error, Result};
use crate::pdf_parse::{self, Budget, Failure};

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
/// lopdf が読む入れ子の深さ。これより深い所は積まずに数だけ覚える。
const MAX_DEPTH: usize = 100;
/// 長さを読めないオブジェクトストリームで、`endstream` を順に試す回数の上限。
const MAX_TRIES: usize = 8;
/// 試し直しと、暗号化されたファイルの 2 つの読みも含めた、展開する量の合計の上限。
const MAX_INFLATED: usize = 4 * MAX_OBJECT_STREAMS;
/// 束の中の物 1 つが、番号ごとの控えに取る分。
const MEMBER: usize = VALUE + 32;
/// 束の番号の表が同じ所を何度も指す時に、なめ直してよい量。中身の長さの倍数と、下駄。
const RESCAN: usize = 4;
const RESCAN_FLOOR: usize = 64 * 1024;
/// lopdf はストリームの中身と、暗号化されたファイルでは物ごとの字を写して持つ。その合計の
/// 上限は、ファイルの 2 倍とこの値の大きい方。
const COPIED_FLOOR: usize = 64 * 1024 * 1024;
/// 相互参照表の項目 1 つの分。
const XREF_ENTRY: usize = 64;
/// lopdf は `XRefStm` が出るたびに表を展開し直す。その合計の上限。
const MAX_XREF_REREAD: usize = 512 * 1024 * 1024;
/// コメントをさかのぼって探す時の、1 行の長さの上限。
const LONGEST_LINE: usize = 1024;

/// ファイル長によらず後書きの辞書を読める量。
const TRAILER_FLOOR: usize = 64 * 1024;

/// 番号と世代。
type Id = (u32, u16);

/// 物の頭の番号の数字の並びと、世代。
#[derive(Debug, Clone, Copy)]
struct Numbers {
    start: usize,
    end: usize,
    generation: u16,
}

/// lopdf が番号として読みうる値。相互参照表は数字の並びの途中も指せるので、後ろの k 桁の
/// 全部を、小さい順に。`u32` に入る値は多くて 10 通り。
fn candidates(bytes: &[u8], numbers: Numbers) -> impl Iterator<Item = u32> + '_ {
    let digits = &bytes[numbers.start..numbers.end];
    let mut last = None;
    (1..=digits.len().min(10)).filter_map(move |k| {
        let value = digits[digits.len() - k..]
            .iter()
            .fold(0u64, |value, &digit| value * 10 + u64::from(digit - b'0'));
        let value = u32::try_from(value).ok()?;
        // 上の桁が 0 なら、同じ値。
        (last.replace(value) != Some(value)).then_some(value)
    })
}
/// `Encrypt` と ID の値を作る時に持てる量。
const MOST_TRAILER_VALUE: usize = 1 << 20;

/// 1 バイトずつ足していく字の列と名前が取るバイト数。
fn held(length: usize) -> usize {
    match length {
        0 => 0,
        // 断片ごとに伸びる入れ物は、長さの 2 倍まで取る。
        _ => length.saturating_mul(2).max(FIRST_BYTES),
    }
}

/// 上限を超えるファイルは、`LimitExceeded` にする。
pub(crate) fn check(bytes: &[u8], password: Option<&str>) -> Result<()> {
    crate::cancel::check()?;
    count(bytes, MAX_PARSED, password).map(drop)
}

/// 束の読み方。
enum Cipher {
    /// 暗号化していない。
    None,
    /// 鍵が 1 つに決まらない。束があれば開かない。
    Unknown,
    /// 鍵を作れない。lopdf も解かないので、束は数えない。
    Shut,
    Key(Box<EncryptionState>),
}

/// lopdf が後書きとして使いうる辞書（`trailer` の後ろと、相互参照ストリームの辞書）から
/// 集めた、鍵を決める値。違いは有無だけを覚える。
#[derive(Default)]
struct Trailers {
    encrypt: Option<Object>,
    id: Option<Vec<u8>>,
    encrypt_differs: bool,
    id_differs: bool,
    /// `Root` があるのに `Encrypt` の無い物がある。
    open: bool,
    /// 辞書を読める残りの量と、超えたか。
    room: usize,
    over: bool,
}

impl Trailers {
    /// `bytes` の頭の辞書を読む。値は作らず、一番外の 3 つの鍵の位置だけを見る。
    fn add(&mut self, bytes: &[u8]) {
        let bytes = after_space(bytes);
        if self.over || !bytes.starts_with(b"<<") {
            return;
        }
        let seen = &bytes[..bytes.len().min(self.room)];
        let Some(keys) = trailer_keys(seen) else {
            // 閉じない辞書は後書きでない。予算で切った時は分からない。
            self.over |= seen.len() < bytes.len();
            self.room -= seen.len();
            return;
        };
        self.room -= keys.length;
        let Some(at) = keys.encrypt else {
            // `Root` の無い物（線形化した本の 2 つ目の後書き）は、続きの表だけ。
            self.open |= keys.root;
            return;
        };
        // 値が読めない後書きは lopdf も使わないので、数えない。
        let Some(encrypt) = self.value(&bytes[at..keys.length]) else {
            return;
        };
        let id = keys.id.and_then(|at| {
            let array = after_space(&bytes[at..keys.length]);
            let first = after_space(array.strip_prefix(b"[")?);
            match self.value(first)? {
                Object::String(id, _) => Some(id),
                _ => None,
            }
        });
        match &self.encrypt {
            None => (self.encrypt, self.id) = (Some(encrypt), id),
            Some(known) => {
                self.encrypt_differs |= *known != encrypt;
                self.id_differs |= self.id != id;
            }
        }
    }

    /// 予算の中で値を 1 つ作る。予算に入らなければ、決まらない。
    fn value(&mut self, bytes: &[u8]) -> Option<Object> {
        let mut budget = Budget {
            held: self.room.min(MOST_TRAILER_VALUE),
            scanned: self.room,
            unchecked: 0,
        };
        let value = pdf_parse::direct(bytes, &mut budget);
        self.room = budget.scanned.min(self.room);
        // 構文の誤った値は lopdf も読めないので、無い物とする。
        self.over |= value
            .as_ref()
            .is_err_and(|failure| !matches!(failure, Failure::Syntax));
        value.ok()
    }

    /// 束を解読する鍵。
    fn cipher(&self, bytes: &[u8], heads: &[usize], password: Option<&str>) -> Result<Cipher> {
        if self.over {
            return Ok(Cipher::Unknown);
        }
        let Some(encrypt) = &self.encrypt else {
            return Ok(Cipher::None);
        };
        if self.open || self.encrypt_differs {
            return Ok(Cipher::Unknown);
        }
        let dictionary = match encrypt {
            // 暗号の辞書の番号の物は、ファイルに 1 つだけ。番号の並びの後ろの桁だけが合う
            // 物は、lopdf が鍵を作れる辞書の時だけ数える。
            &Object::Reference((number, _)) => {
                let mut found = None;
                let mut spare = bytes.len().saturating_mul(2).max(TRAILER_FLOOR);
                for (at, id) in objects(bytes, heads) {
                    if !candidates(bytes, id).any(|candidate| candidate == number) {
                        continue;
                    }
                    crate::cancel::check()?;
                    if value_of(bytes, (id.start, id.end)) != Some(number) {
                        match standard_dictionary(after_space(&bytes[at + 3..]), &mut spare) {
                            Some(false) => continue,
                            Some(true) => {}
                            None => return Ok(Cipher::Unknown),
                        }
                    }
                    if found.replace(at).is_some() {
                        return Ok(Cipher::Unknown);
                    }
                }
                found.and_then(|at| read_dictionary(after_space(&bytes[at + 3..])))
            }
            Object::Dictionary(dictionary) => Some(dictionary.clone()),
            _ => None,
        };
        Ok(dictionary.map_or(Cipher::Unknown, |dictionary| {
            self.key(encrypt, dictionary, password)
        }))
    }

    fn key(&self, encrypt: &Object, dictionary: Dictionary, password: Option<&str>) -> Cipher {
        let revision = dictionary.get(b"R").and_then(Object::as_i64);
        // R5 と R6 は鍵に ID を使わない。
        if self.id_differs && !revision.is_ok_and(|revision| revision >= 5) {
            return Cipher::Unknown;
        }
        let mut doc = Document::new();
        if let Some(id) = &self.id {
            let id = Object::String(id.clone(), lopdf::StringFormat::Hexadecimal);
            doc.trailer.set("ID", vec![id.clone(), id]);
        }
        doc.trailer.set("Encrypt", encrypt.clone());
        if let &Object::Reference(id) = encrypt {
            doc.objects.insert(id, Object::Dictionary(dictionary));
        }
        // lopdf と同じく、空のパスワード、呼ぶ側の 1 つの順に試す。
        let given = [Some(""), password];
        let Some(password) = given
            .into_iter()
            .flatten()
            .find(|password| doc.authenticate_password(password).is_ok())
        else {
            return Cipher::Shut;
        };
        // 鍵を作る時は、版に合わせて直したパスワードを使う。
        encryption::PasswordAlgorithm::try_from(&doc)
            .ok()
            .and_then(|algorithm| algorithm.sanitize_password(password).ok())
            .and_then(|password| EncryptionState::decode(&doc, &password).ok())
            .map_or(Cipher::Unknown, |state| Cipher::Key(Box::new(state)))
    }
}

struct TrailerKeys {
    /// 閉じる `>>` までの長さ。
    length: usize,
    root: bool,
    /// 鍵の名前の後ろの位置。
    encrypt: Option<usize>,
    id: Option<usize>,
    filter: Option<usize>,
}

/// `<<` で始まる辞書を字句だけでなめる。閉じなければ `None`。
fn trailer_keys(bytes: &[u8]) -> Option<TrailerKeys> {
    let mut keys = TrailerKeys {
        length: 0,
        root: false,
        encrypt: None,
        id: None,
        filter: None,
    };
    let mut at = 2;
    let mut depth = 1usize;
    // 一番外で鍵を読んだ直後。次の名前は値。
    let mut after_key = false;
    loop {
        at = bytes.len() - after_space(bytes.get(at..)?).len();
        match *bytes.get(at)? {
            b'<' if bytes.get(at + 1) == Some(&b'<') => {
                (depth, at, after_key) = (depth + 1, at + 2, false);
            }
            b'>' if bytes.get(at + 1) == Some(&b'>') => {
                (depth, at) = (depth - 1, at + 2);
                if depth == 0 {
                    keys.length = at;
                    return Some(keys);
                }
            }
            b'[' => (depth, at, after_key) = (depth + 1, at + 1, false),
            b']' => (depth, at) = (depth.saturating_sub(1).max(1), at + 1),
            b'(' => {
                let mut open = 0usize;
                loop {
                    match *bytes.get(at)? {
                        b'\\' => at += 1,
                        b'(' => open += 1,
                        b')' => open -= 1,
                        _ => {}
                    }
                    at += 1;
                    if open == 0 {
                        break;
                    }
                }
                after_key = false;
            }
            b'<' => {
                at += bytes[at..].iter().position(|&byte| byte == b'>')? + 1;
                after_key = false;
            }
            b'/' => {
                let length = bytes[at + 1..]
                    .iter()
                    .take_while(|&&byte| is_regular(byte))
                    .count();
                let name = &bytes[at + 1..at + 1 + length];
                at += 1 + length;
                if depth != 1 {
                    continue;
                }
                if after_key {
                    after_key = false;
                    continue;
                }
                after_key = true;
                match &*decoded(name) {
                    b"Root" => keys.root = true,
                    b"Encrypt" => keys.encrypt = Some(at),
                    b"ID" => keys.id = Some(at),
                    b"Filter" => keys.filter = Some(at),
                    _ => {}
                }
            }
            byte if !is_regular(byte) => at += 1,
            _ => {
                at += bytes[at..]
                    .iter()
                    .take_while(|&&byte| is_regular(byte))
                    .count();
                after_key = false;
            }
        }
    }
}

/// 名前が `name` になる物の数。`#xx` で書いた形も数える。
fn names(bytes: &[u8], name: &[u8]) -> Result<usize> {
    let (mut found, mut from) = (0, 0);
    // 1 字目が `name` と違う名前は読まない。
    let Some(&initial) = name.first() else {
        return Ok(0);
    };
    let starts = move |a, b| (a == b'/') & ((b == initial) | (b == b'#'));
    while let Some(hit) = bytes.get(from..).and_then(|rest| first_where(rest, starts)) {
        crate::cancel::check()?;
        from += hit + 1;
        found += usize::from(is_name(&bytes[from..], name));
    }
    Ok(found)
}

/// 空白とコメントを飛ばした残り。
fn after_space(mut bytes: &[u8]) -> &[u8] {
    loop {
        match bytes.first() {
            Some(&byte) if is_space(byte) => bytes = &bytes[1..],
            Some(b'%') => {
                let end = bytes
                    .iter()
                    .position(|&byte| matches!(byte, b'\r' | b'\n'))
                    .unwrap_or(bytes.len());
                bytes = &bytes[end..];
            }
            _ => return bytes,
        }
    }
}

/// 先頭の数字の並びと、その残り。
fn number<T: std::str::FromStr>(bytes: &[u8]) -> Option<(T, &[u8])> {
    let length = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    let value = std::str::from_utf8(&bytes[..length]).ok()?.parse().ok()?;
    Some((value, &bytes[length..]))
}

/// `at` より前の数字の並びの始まりと終わり。間の空白は飛ばす。`comments` なら、コメントも
/// 飛ばす。
fn digits_before(bytes: &[u8], mut at: usize, comments: bool) -> Option<(usize, usize)> {
    loop {
        let mut line_ended = false;
        while at > 0 && is_space(bytes[at - 1]) {
            line_ended |= matches!(bytes[at - 1], b'\r' | b'\n');
            at -= 1;
        }
        if !(comments && line_ended) {
            break;
        }
        let from = at.saturating_sub(LONGEST_LINE);
        let line = bytes[from..at]
            .iter()
            .rposition(|&byte| matches!(byte, b'\r' | b'\n'))
            .map_or(from, |found| from + found + 1);
        match bytes[line..at].iter().position(|&byte| byte == b'%') {
            Some(found) => at = line + found,
            None => break,
        }
    }
    let end = at;
    while at > 0 && bytes[at - 1].is_ascii_digit() {
        at -= 1;
    }
    (at < end).then_some((at, end))
}

/// 数字の並びの値。
fn value_of<T: std::str::FromStr>(bytes: &[u8], (start, end): (usize, usize)) -> Option<T> {
    std::str::from_utf8(&bytes[start..end]).ok()?.parse().ok()
}

/// `at` の語の前にある番号の並びと世代。番号は何桁でもよい。lopdf は間の空白とコメントを
/// 0 個以上読む。コメントの中の数字を番号と取り違えないよう、飛ばす読みと飛ばさない読みの
/// 両方を試す。
fn head_before(bytes: &[u8], at: usize) -> Option<Numbers> {
    [false, true].into_iter().find_map(|comments| {
        let generation = digits_before(bytes, at, comments)?;
        let (start, end) = digits_before(bytes, generation.0, comments)?;
        Some(Numbers {
            start,
            end,
            generation: value_of(bytes, generation)?,
        })
    })
}

/// `R` の前の参照。lopdf は番号の並びの全体を読む。
fn reference_before(bytes: &[u8], at: usize) -> Option<Id> {
    let numbers = head_before(bytes, at)?;
    let number = value_of(bytes, (numbers.start, numbers.end))?;
    Some((number, numbers.generation))
}

/// `sweep` が控えた物の頭。`heads` は `obj` の 3 字の位置。
fn objects<'a>(bytes: &'a [u8], heads: &'a [usize]) -> impl Iterator<Item = (usize, Numbers)> + 'a {
    heads
        .iter()
        .filter_map(|&at| head_before(bytes, at).map(|numbers| (at, numbers)))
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

/// 見積もり（バイト）と、展開したオブジェクトストリームの合計。
#[cfg(test)]
fn estimate(bytes: &[u8], limit: usize) -> Result<(usize, usize)> {
    count(bytes, limit, None)
}

fn count(bytes: &[u8], limit: usize, password: Option<&str>) -> Result<(usize, usize)> {
    let mut scan = Scan::new(bytes.len(), limit);
    scan.run(bytes, false)?;
    scan.sweep(bytes)?;
    scan.cipher = scan.trailers.cipher(bytes, &scan.heads, password)?;
    scan.packed_streams(bytes)?;
    scan.lengths_elsewhere(bytes)?;
    scan.raw_copies(bytes)?;
    scan.rereads(bytes)?;
    Ok((scan.parsed, scan.unpacked))
}

/// 束として解かれうるストリーム。鍵が決まってから数える。
struct Packed {
    id: Option<Numbers>,
    /// 辞書の始まりと終わり。
    dictionary: (usize, usize),
    /// 中身の始まりと、切った所。
    start: usize,
    end: usize,
    /// 書かれた長さのとおりに切れた。
    exact: bool,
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
    id: Option<Numbers>,
    /// 長さが参照の時の、指す物。
    length_ref: Option<Id>,
    /// 相互参照ストリームに要る鍵。
    has_w: bool,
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
    cipher: Cipher,
    trailers: Trailers,
    packed: Vec<Packed>,
    /// なめた時に物の頭と見た `obj` の位置。前から順。
    heads: Vec<usize>,
    /// lopdf が写して持つストリームの中身の合計と、その上限。
    copied: usize,
    copy_limit: usize,
    /// `endstream` を探して読んだ量。
    searched: usize,
    /// 長さが参照のストリームの、中身の始まりと指す物。
    deferred: Vec<(usize, Id)>,
    /// 相互参照ストリームを展開した長さの最大。
    longest_xref: usize,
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

/// `at` 以降で最初に `word`（2 字以上）が現れる位置。
fn find(bytes: &[u8], at: usize, word: &[u8]) -> Option<usize> {
    // まれな字（`j`、`x`）を含む 2 字を手がかりにする。
    let anchor = word
        .iter()
        .position(|byte| matches!(byte, b'j' | b'x'))
        .map_or(0, |found| found.saturating_sub(1));
    let pair = [*word.get(anchor)?, *word.get(anchor + 1)?];
    let mut from = at.checked_add(anchor)?;
    loop {
        let hit = from + first_where(bytes.get(from..)?, |a, b| (a == pair[0]) & (b == pair[1]))?;
        if bytes[hit - anchor..].starts_with(word) {
            return Some(hit - anchor);
        }
        from = hit + 1;
    }
}

/// 最初に `wanted` の 2 字が並ぶ位置。無い所は、まとめて比べる形（コンパイラがベクトル命令に
/// する）で読み飛ばす。画像の多いファイルでは、ここの速さが開く時間に出る。
fn first_where(bytes: &[u8], wanted: impl Fn(u8, u8) -> bool) -> Option<usize> {
    const WIDE: usize = 64;
    let mut at = 0;
    while let Some(chunk) = bytes.get(at..at + WIDE + 1) {
        // 長さを型で決めた 2 列にして、印の列を作ってから畳むと、比べる命令が少なく済む。
        let (Some(first), Some(second)) = (chunk.first_chunk::<WIDE>(), chunk.last_chunk::<WIDE>())
        else {
            break;
        };
        let mut hit = [0u8; WIDE];
        for ((hit, &a), &b) in hit.iter_mut().zip(first).zip(second) {
            *hit = u8::from(wanted(a, b));
        }
        if hit.iter().fold(0, |found, &hit| found | hit) != 0 {
            break;
        }
        at += WIDE;
    }
    bytes[at..]
        .windows(2)
        .position(|window| wanted(window[0], window[1]))
        .map(|found| at + found)
}

/// `obj`・`trailer`・`xref` の手がかりになる 2 字（`bj` と `tr`・`xr`）。比べる回数を
/// 減らすため、`t` と `x` はまとめて選ぶ。余分に当たる組は、呼ぶ側が語を確かめて捨てる。
fn is_mark(a: u8, b: u8) -> bool {
    ((a == b'b') & (b == b'j')) | (((a | 0x0c) == 0x7c) & (b == b'r'))
}

impl Scan {
    /// `length` は読むファイルの長さ。
    fn new(length: usize, limit: usize) -> Self {
        Scan {
            parsed: 0,
            limit,
            unpacked: 0,
            inflated: 0,
            frames: Vec::new(),
            deep: 0,
            cipher: Cipher::None,
            trailers: Trailers {
                room: length.saturating_mul(RESCAN).saturating_add(TRAILER_FLOOR),
                ..Trailers::default()
            },
            packed: Vec::new(),
            heads: Vec::new(),
            copied: 0,
            copy_limit: length.saturating_mul(2).max(COPIED_FLOOR),
            searched: 0,
            deferred: Vec::new(),
            longest_xref: 0,
        }
    }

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
        self.value_at(bytes, member).map(|(read, _)| read)
    }

    /// [`Self::run`] と同じで、最後に開いた一番外の辞書も返す。
    fn value_at(&mut self, bytes: &[u8], member: bool) -> Result<(usize, Head)> {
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
                            id: head.id,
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
                                    Some(b'L' | b'F' | b'N' | b'W' | b'#') => match &*decoded(name)
                                    {
                                        b"Length" => Name::Length,
                                        b"First" => Name::First,
                                        b"N" => Name::N,
                                        b"W" => {
                                            head.has_w = true;
                                            Name::Other
                                        }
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
                            head.id = head_before(bytes, at - length);
                            if head.id.is_some() {
                                self.heads.push(at - length);
                            }
                            after_obj = true;
                        }
                        b"R" => {
                            self.reference();
                            if self.frames.len() == 1 && head.name == Name::Length {
                                head.length = None;
                                head.length_ref = reference_before(bytes, at - length);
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
        Ok((at.min(bytes.len()), head))
    }

    /// ファイル全体を 1 回だけなめて、`run` が読まなかった物の頭、後書き、本文の相互参照表を
    /// 数える。全部の物の頭の位置を `heads` に残す。
    fn sweep(&mut self, bytes: &[u8]) -> Result<()> {
        let seen = std::mem::take(&mut self.heads);
        let mut next = seen.iter().copied().peekable();
        let mut heads = Vec::new();
        let mut room = bytes.len().saturating_mul(RESCAN) + RESCAN_FLOOR;
        let mut no_end = false;
        let mut table_end = 0;
        let mut from = 0;
        while let Some(hit) = bytes
            .get(from..)
            .and_then(|rest| first_where(rest, is_mark))
        {
            let hit = from + hit;
            from = hit + 1;
            crate::cancel::check()?;
            let rest = &bytes[hit..];
            match rest[1] {
                // 手がかりは `obj` の 2 字目から。
                b'j' if hit > 0 && bytes[hit - 1] == b'o' => {
                    let at = hit - 1;
                    let Some(id) = head_before(bytes, at) else {
                        continue;
                    };
                    heads.push(at);
                    while next.peek().is_some_and(|&seen| seen < at) {
                        next.next();
                    }
                    if next.peek() != Some(&at) {
                        self.other_head(bytes, at, id, &mut room, &mut no_end)?;
                    }
                }
                b'r' if rest.starts_with(b"trailer") => self.trailers.add(&rest[7..]),
                b'r' if hit >= table_end
                    && rest.starts_with(b"xref")
                    && !bytes[..hit].ends_with(b"start") =>
                {
                    table_end = self.text_table(bytes, hit + 4)?;
                }
                _ => {}
            }
        }
        self.heads = heads;
        Ok(())
    }

    /// `at` の `obj` の物を数える。
    fn other_head(
        &mut self,
        bytes: &[u8],
        at: usize,
        id: Numbers,
        room: &mut usize,
        no_end: &mut bool,
    ) -> Result<()> {
        self.charge(VALUE)?;
        let value = &bytes[at + 3..];
        let (read, mut head) = self.value_at(value, true)?;
        *room = room
            .checked_sub(read)
            .ok_or_else(|| Error::limit_exceeded("pdf parsed objects"))?;
        let rest = after_space(&value[read..]);
        if head.end > head.start && rest.starts_with(b"stream") {
            head.id = Some(id);
            head.start += at + 3;
            head.end += at + 3;
            self.stream(bytes, bytes.len() - rest.len() + 6, &head, no_end)?;
        }
        Ok(())
    }

    /// 本文の相互参照表の項目を数えて、表の終わりを返す。`startxref` はどの位置も指せるので、
    /// 全部の `xref` で呼ぶ。
    fn text_table(&mut self, bytes: &[u8], from: usize) -> Result<usize> {
        let mut rest = &bytes[from..];
        // 数の組が節の頭で、`n` か `f` が続けば項目。
        while let Some((_, after)) = number::<u64>(after_space(rest)) {
            if self.parsed % (1 << 20) < XREF_ENTRY {
                crate::cancel::check()?;
            }
            let Some((_, after)) = number::<u64>(after_space(after)) else {
                break;
            };
            rest = after_space(after);
            if matches!(rest.first(), Some(b'n' | b'f')) {
                rest = &rest[1..];
                self.charge(XREF_ENTRY)?;
            }
        }
        Ok(bytes.len() - rest.len())
    }

    /// 写して持つ量を足す。
    fn copy(&mut self, length: usize) -> Result<()> {
        self.copied = self.copied.saturating_add(length);
        if self.copied > self.copy_limit {
            return Err(Error::limit_exceeded("pdf stream bytes"));
        }
        Ok(())
    }

    /// 長さが参照のストリームの写し。指す物がただ 1 つの整数で、その先に `endstream` が
    /// あればその長さ、なければファイルの終わりまで。
    fn lengths_elsewhere(&mut self, bytes: &[u8]) -> Result<()> {
        if self.deferred.is_empty() {
            return Ok(());
        }
        let deferred = std::mem::take(&mut self.deferred);
        // 番号ごとの値の候補。
        let mut found: HashMap<Id, BTreeSet<usize>> = HashMap::new();
        let wanted: HashSet<Id> = deferred.iter().map(|&(_, id)| id).collect();
        for (at, numbers) in objects(bytes, &self.heads) {
            let ids = || {
                candidates(bytes, numbers)
                    .map(|number| (number, numbers.generation))
                    .filter(|id| wanted.contains(id))
            };
            if ids().next().is_none() {
                continue;
            }
            crate::cancel::check()?;
            let Some((value, rest)) = number::<usize>(after_space(&bytes[at + 3..])) else {
                continue;
            };
            if !after_space(rest).starts_with(b"endobj") {
                continue;
            }
            for id in ids() {
                found.entry(id).or_default().insert(value);
            }
        }
        // 定義が複数あれば、`endstream` が続く長さのうち一番長い物。
        // 1 つの定義を多くのストリームが指すファイルで手間が掛け算にならないように、確かめる
        // 回数を限る。使い切った後は、ファイルの終わりまで。
        let mut tries = bytes.len();
        for (start, id) in deferred {
            crate::cancel::check()?;
            let length = found.get(&id).and_then(|values| {
                values.iter().rev().copied().find(|&length| {
                    let allowed = tries > 0;
                    tries = tries.saturating_sub(1);
                    allowed && ends_at(bytes, start, length)
                })
            });
            self.copy(length.unwrap_or(bytes.len() - start))?;
        }
        Ok(())
    }

    /// 暗号化されたファイルでは、lopdf は物ごとに次の `endobj` までを写す。
    fn raw_copies(&mut self, bytes: &[u8]) -> Result<()> {
        if matches!(self.cipher, Cipher::None) {
            return Ok(());
        }
        let mut copied = 0usize;
        let mut end = 0;
        for &at in &self.heads {
            crate::cancel::check()?;
            if end < at {
                match find(bytes, at, b"endobj") {
                    Some(found) => end = found,
                    None => break,
                }
            }
            copied = copied.saturating_add(end + 6 - at);
            if copied > self.copy_limit {
                return Err(Error::limit_exceeded("pdf stream bytes"));
            }
        }
        Ok(())
    }

    /// lopdf が相互参照ストリームを展開し直す量。
    fn rereads(&mut self, bytes: &[u8]) -> Result<()> {
        if self.longest_xref == 0 {
            return Ok(());
        }
        let times = names(bytes, b"XRefStm")?;
        if times.saturating_mul(self.longest_xref) > MAX_XREF_REREAD {
            return Err(Error::limit_exceeded("pdf parsed objects"));
        }
        Ok(())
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
        let stated = head
            .length
            .filter(|&length| ends_at(bytes, start, length))
            .map(|length| start + length);
        match (stated, head.length_ref) {
            (Some(end), _) => self.copy(end - start)?,
            (None, Some(id)) => self.deferred.push((start, id)),
            // 直接の長さが違う時、lopdf は後ろの区切りから長さを立て直すか、読むのをやめる。
            (None, None) if head.length.is_some() => {
                let length = self.recovered(bytes, start)?;
                self.copy(length)?;
            }
            (None, None) => self.copy(bytes.len() - start)?,
        }
        let end = match stated {
            Some(end) => Some(end),
            None if *no_end => None,
            None => {
                let found = find(bytes, start, b"endstream");
                *no_end = found.is_none();
                self.search(bytes, found.unwrap_or(bytes.len()) - start)?;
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
            self.packed.push(Packed {
                id: head.id,
                dictionary: (head.start, head.end),
                start,
                end,
                exact: stated.is_some(),
            });
        }
        if head.has_w {
            self.trailers.add(&bytes[head.start..]);
            self.xref_stream(&bytes[head.start..head.end], &bytes[start..end])?;
        }
        Ok(end)
    }

    /// `endstream` を探して読んだ量を足す。
    fn search(&mut self, bytes: &[u8], length: usize) -> Result<()> {
        self.searched = self.searched.saturating_add(length);
        if self.searched > bytes.len().saturating_mul(RESCAN) + RESCAN_FLOOR {
            return Err(Error::limit_exceeded("pdf stream bytes"));
        }
        Ok(())
    }

    /// 改行の後にあり `endobj` が続く最初の `endstream` までの長さ。無ければ、写されない。
    fn recovered(&mut self, bytes: &[u8], start: usize) -> Result<usize> {
        let mut from = start;
        while let Some(at) = find(bytes, from, b"endstream") {
            self.search(bytes, at + 9 - from)?;
            from = at + 9;
            if matches!(bytes[at - 1], b'\r' | b'\n')
                && after_space(&bytes[from..]).starts_with(b"endobj")
            {
                return Ok(at - start);
            }
        }
        self.search(bytes, bytes.len() - from)?;
        Ok(0)
    }

    /// 相互参照ストリームの項目を数える。
    fn xref_stream(&mut self, dictionary: &[u8], content: &[u8]) -> Result<()> {
        let Some(dictionary) = read_dictionary(dictionary) else {
            return Ok(());
        };
        let Ok(widths) = dictionary.get(b"W").and_then(Object::as_array) else {
            return Ok(());
        };
        let width = widths
            .iter()
            .filter_map(|width| width.as_i64().ok())
            .fold(0i64, i64::saturating_add)
            .max(1) as usize;
        let mut stream = Stream::new(dictionary, content.to_vec());
        let length = if stream.filters().map_or(true, |filters| filters.is_empty()) {
            content.len()
        } else {
            let (_, size) = self.inflate(&stream)?;
            stream.content = Vec::new();
            size
        };
        self.longest_xref = self.longest_xref.max(length);
        self.charge((length / width).saturating_mul(XREF_ENTRY))
    }

    /// 控えた束を、鍵の決まり方に合わせて数える。
    fn packed_streams(&mut self, bytes: &[u8]) -> Result<()> {
        let cipher = std::mem::replace(&mut self.cipher, Cipher::None);
        for packed in std::mem::take(&mut self.packed) {
            crate::cancel::check()?;
            let state = match &cipher {
                Cipher::Unknown => {
                    return Err(Error::limit_exceeded("pdf encryption not determined"));
                }
                Cipher::Shut => break,
                Cipher::None => None,
                Cipher::Key(state) => Some(&**state),
            };
            // 束の印があるのに読めない辞書は、展開の上限いっぱいとして数える。
            let (from, to) = packed.dictionary;
            let Some(dictionary) = read_dictionary(&bytes[from..to]) else {
                self.hold(MAX_OBJECT_STREAM)?;
                continue;
            };
            let Ok(Ok(first)) = dictionary
                .get(b"First")
                .and_then(Object::as_i64)
                .map(usize::try_from)
            else {
                continue;
            };
            if dictionary.get(b"N").and_then(Object::as_i64).is_err() {
                continue;
            }
            let before = (self.parsed, self.unpacked);
            self.object_stream(bytes, &packed, dictionary.clone(), first, None)?;
            let (Some(state), Some(numbers)) = (state, packed.id) else {
                continue;
            };
            // R5 と R6 の鍵は番号を使わないので、1 回。
            let mut ids = candidates(bytes, numbers);
            let first_id = ids.next();
            let rest = (state.revision() < 5).then_some(ids).into_iter().flatten();
            // 暗号化されたファイルでは、平文の読みと鍵の読みの一番大きい方。
            let mut most = (self.parsed, self.unpacked);
            for number in first_id.into_iter().chain(rest) {
                (self.parsed, self.unpacked) = before;
                let key = Some((state, (number, numbers.generation)));
                self.object_stream(bytes, &packed, dictionary.clone(), first, key)?;
                most = (most.0.max(self.parsed), most.1.max(self.unpacked));
            }
            (self.parsed, self.unpacked) = most;
        }
        self.cipher = cipher;
        Ok(())
    }

    /// 束の中身を展開して、中の物を数える。`key` があれば解読してから。
    fn object_stream(
        &mut self,
        bytes: &[u8],
        packed: &Packed,
        dictionary: Dictionary,
        first: usize,
        key: Option<(&EncryptionState, Id)>,
    ) -> Result<()> {
        let &Packed {
            start, end, exact, ..
        } = packed;
        let mut stream = Stream::new(dictionary, Vec::new());
        // ふつうの束は、1 回の展開で中身と終わりの両方を知る。
        let (unfiltered, simple) = {
            let filters = stream.filters().unwrap_or_default();
            let flate = matches!(filters[..], [b"FlateDecode" | b"Fl"]);
            (
                filters.is_empty(),
                flate && !stream.dict.has(b"DecodeParms"),
            )
        };
        if unfiltered && key.is_none() {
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
            if let Some((state, id)) = key {
                let mut object = Object::Stream(stream);
                // 解ききれなくても、解けた所まで数える。
                let _ = encryption::decrypt_object(state, id, &mut object);
                let Object::Stream(plain) = object else {
                    return Ok(());
                };
                stream = plain;
            }
            let (content, size, ended) = if unfiltered {
                let content = std::mem::take(&mut stream.content);
                let size = content.len();
                (content, size, false)
            } else if simple {
                self.flate(&stream.content)?
            } else {
                let (content, size) = self.inflate(&stream)?;
                // 長さのとおりに切れた物は、後ろを足して試さないので調べない。
                (content, size, !exact && settled(&stream))
            };
            most = most.max(size);
            if content.len() > best.len() {
                best = content;
            }
            tries += 1;
            if exact {
                break;
            }
            end = find(bytes, at + 1, b"endstream");
            if ended {
                break;
            }
            if end.is_some() && tries == MAX_TRIES {
                return Err(Error::limit_exceeded("pdf object stream bytes"));
            }
        }
        self.hold(most)?;
        self.members(&best, first)
    }

    /// `FlateDecode` だけの中身の、展開した中身と量と、後ろを足しても変わらないか。
    /// lopdf と同じに、壊れた所までの分を返し、何も出なければ生の deflate として読む。
    fn flate(&mut self, data: &[u8]) -> Result<(Vec<u8>, usize, bool)> {
        crate::cancel::check()?;
        let mut content = Vec::new();
        let mut settled = decompress(true, data, Some(&mut content));
        if content.is_empty() && settled {
            settled = decompress(false, data.get(2..).unwrap_or_default(), Some(&mut content));
        }
        let size = content.len();
        self.inflated = self.inflated.saturating_add(size);
        if size > MAX_OBJECT_STREAM || self.inflated > MAX_INFLATED {
            return Err(Error::limit_exceeded("pdf object stream bytes"));
        }
        Ok((content, size, settled))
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

/// `start` から `length` バイトの後ろに `endstream` があるか。
fn ends_at(bytes: &[u8], start: usize, length: usize) -> bool {
    let Some(rest) = start.checked_add(length).and_then(|end| bytes.get(end..)) else {
        return false;
    };
    let blanks = rest.iter().take(4).take_while(|&&b| is_space(b)).count();
    rest[blanks..].starts_with(b"endstream")
}

/// `bytes` の頭が、lopdf が鍵を作れる暗号の辞書か。`spare` は読んでよい残りの量で、
/// 読み切れなければ `None`。
fn standard_dictionary(bytes: &[u8], spare: &mut usize) -> Option<bool> {
    if !bytes.starts_with(b"<<") {
        return Some(false);
    }
    // 値は作らずに、一番外の `Filter` を見る。
    let seen = &bytes[..bytes.len().min(*spare)];
    let Some(keys) = trailer_keys(seen) else {
        *spare -= seen.len();
        return (seen.len() == bytes.len()).then_some(false);
    };
    *spare -= keys.length;
    let standard = keys.filter.is_some_and(|at| {
        let value = after_space(&bytes[at..keys.length]);
        value.first() == Some(&b'/') && is_name(&value[1..], b"Standard")
    });
    if !standard {
        return Some(false);
    }
    // 構文が誤っていれば、lopdf はこの辞書から鍵を作れない。
    let mut budget = Budget {
        held: MOST_TRAILER_VALUE,
        scanned: MAX_PARSED,
        unchecked: 0,
    };
    let value = pdf_parse::direct(&bytes[..keys.length], &mut budget);
    Some(!matches!(value, Err(Failure::Syntax)))
}

/// 名前の字の並びを `#xx` まで解くと `name` になるか。
fn is_name(rest: &[u8], name: &[u8]) -> bool {
    let length = rest
        .iter()
        .take(name.len() * 3 + 1)
        .take_while(|&&byte| is_regular(byte))
        .count();
    length >= name.len() && *decoded(&rest[..length]) == *name
}

fn read_dictionary(bytes: &[u8]) -> Option<lopdf::Dictionary> {
    let mut budget = Budget {
        held: MAX_PARSED,
        scanned: MAX_PARSED,
        unchecked: 0,
    };
    match pdf_parse::direct(bytes, &mut budget) {
        Ok(Object::Dictionary(dictionary)) => Some(dictionary),
        _ => None,
    }
}

/// 後ろを足して切り直しても、展開の結果が変わらないか。圧縮の終わりに着いたか、壊れた所に
/// 当たった時。`FlateDecode` で始まらない物は分からないので `false`。
fn settled(stream: &Stream) -> bool {
    let first = stream
        .filters()
        .ok()
        .and_then(|filters| filters.first().copied());
    if !matches!(first, Some(b"FlateDecode" | b"Fl")) {
        return false;
    }
    let data = stream.content.as_slice();
    let mut any = Vec::new();
    // zlib で何か出て誤りになった時は、lopdf が生の読みに回っても同じ所で止まるので、
    // 真でよい。何も出ずに壊れていれば、lopdf と同じに生の deflate として見る。
    let settled = decompress(true, data, Some(&mut any));
    if settled && any.is_empty() {
        return decompress(false, data.get(2..).unwrap_or_default(), None);
    }
    settled
}

/// `data` を展開して `keep` に足す。入力の終わりより手前で止まれば `true`。
/// `MAX_OBJECT_STREAM` を超えた所でやめる。
fn decompress(zlib: bool, data: &[u8], mut keep: Option<&mut Vec<u8>>) -> bool {
    use flate2::{Decompress, FlushDecompress, Status};
    let mut decompress = Decompress::new(zlib);
    let mut chunk = [0; 8192];
    loop {
        let (read, written) = (decompress.total_in(), decompress.total_out());
        let rest = data.get(read as usize..).unwrap_or_default();
        let status = decompress.decompress(rest, &mut chunk, FlushDecompress::None);
        if let Some(keep) = keep.as_deref_mut() {
            let new = (decompress.total_out() - written) as usize;
            keep.extend_from_slice(&chunk[..new.min(chunk.len())]);
        }
        match status {
            Ok(Status::StreamEnd) | Err(_) => return true,
            Ok(_) => {}
        }
        let stuck = (read, written) == (decompress.total_in(), decompress.total_out());
        if stuck || decompress.total_out() > MAX_OBJECT_STREAM as u64 {
            return !stuck;
        }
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
