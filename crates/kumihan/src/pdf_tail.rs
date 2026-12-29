//! The few objects of a PDF that its facts are in, found through the cross
//! reference data at the end of the file, without reading the rest.
//!
//! Only the way from the end of the file to an object is followed here. What
//! an object says is read by [`crate::pdf_parse`], which reads it as lopdf does
//! and takes its size out of a budget before making it. Anything that is not of
//! the plain shape is `None`, and the caller then reads the whole file.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{Read, Seek, SeekFrom};

use lopdf::{Dictionary, Object, ObjectId};

use crate::pdf_parse::{self, Budget, Failure, Indirect};

/// The most read from the file in all.
const MAX_READ: u64 = 16 * 1024 * 1024;
/// The most read of one object.
const MAX_OBJECT: u64 = 4 * 1024 * 1024;
/// The most a compressed stream may grow to.
const MAX_INFLATED: usize = 16 * 1024 * 1024;
/// The most that the object streams kept may hold in all, once inflated, with
/// the places of their objects. The oldest is dropped to make room.
const MAX_HELD: usize = 32 * 1024 * 1024;
/// The most that object streams are inflated to in all, a stream read again
/// included.
const MAX_UNPACKED: usize = 256 * 1024 * 1024;
/// The most bytes looked through by the parser in all.
const MAX_SCANNED: usize = 256 * 1024 * 1024;
/// The most one object may take while it is parsed, as the parser counts it.
const MAX_ITEM: usize = 96 * 1024 * 1024;
/// The most objects one object stream may list.
const MAX_MEMBERS: usize = 100_000;
/// The most times an object is asked for.
const MAX_LOOKUPS: usize = 200_000;
/// The most cross reference sections followed.
const MAX_SECTIONS: usize = 64;
/// The most cross reference entries kept.
const MAX_ENTRIES: usize = 1_000_000;

#[derive(Clone, Copy)]
enum Entry {
    Free,
    At { offset: u64, generation: u16 },
    Inside { container: u32 },
}

/// `object` が解析した後に取る大きさの見積もり（バイト）。短い字句の並びは、元の
/// 長さの 200 倍を超える大きさになるので、持つ量はこれで数える。項目の多い辞書は、
/// 実際より小さく出ることがある。解析の予算（[`crate::pdf_parse`]）が伸びる途中の
/// 山まで数えるのに対して、ここは出来上がって持ち続ける物の大きさを数える。
pub(crate) fn parsed_size(object: &Object) -> usize {
    // 辞書 1 つの分と、項目 1 つの分。
    const DICTIONARY: usize = 384;
    const ENTRY: usize = 160;
    fn dictionary<'a>(dictionary: &'a Dictionary, rest: &mut Vec<&'a Object>) -> usize {
        if dictionary.is_empty() {
            return 0;
        }
        let mut keys = 0;
        for (key, value) in dictionary.iter() {
            keys += key.capacity();
            rest.push(value);
        }
        DICTIONARY + dictionary.len() * ENTRY + keys
    }
    let mut size = size_of::<Object>();
    let mut rest = vec![object];
    while let Some(object) = rest.pop() {
        size = size.saturating_add(match object {
            Object::Array(items) => {
                rest.extend(items);
                items.capacity() * size_of::<Object>()
            }
            Object::Dictionary(found) => dictionary(found, &mut rest),
            Object::Stream(stream) => {
                dictionary(&stream.dict, &mut rest) + stream.content.capacity()
            }
            Object::String(bytes, _) | Object::Name(bytes) => bytes.capacity(),
            _ => 0,
        });
    }
    size
}

/// The cross reference data of a file, and the file to read objects from.
pub(crate) struct Tail<R> {
    source: R,
    len: u64,
    read: u64,
    entries: BTreeMap<u32, Entry>,
    trailer: Dictionary,
    /// 表にある物の始まりの位置を小さい順に並べた物。物を読むときに作る。
    offsets: Vec<u64>,
    /// 開いたオブジェクトストリームの中身。
    containers: HashMap<u32, Container>,
    /// `containers` の番号を、開いた順に。
    opened: VecDeque<u32>,
    /// `containers` が持っている量。
    held: usize,
    /// ストリームを展開した量の延べ。
    unpacked: usize,
    /// 解析がなめてよい残りのバイト数。
    scanned: usize,
    /// 解析が前に取り消しを確かめてからなめたバイト数。
    unchecked: usize,
    /// 読んだ相互参照ストリームの番号と位置。
    streams: Vec<(u32, u64)>,
    /// [`Tail::object`] を呼んだ回数。
    lookups: usize,
    /// 予算に入らずに断った物と、オブジェクトストリームの番号。二度は読まない。
    refused: HashSet<u32>,
    /// 予算で断った。
    pub(crate) over_budget: bool,
}

/// 展開したオブジェクトストリーム。中の物は、引かれたときに 1 つずつ解く。
struct Container {
    content: Vec<u8>,
    /// 中の物の番号と位置。番号の順で、同じ番号は頭に並んだ順。
    members: Vec<(u32, u32)>,
}

impl Container {
    fn size(&self) -> usize {
        self.content.capacity() + self.members.capacity() * size_of::<(u32, u32)>()
    }
}

/// オブジェクトストリームの頭を読めなかった理由。
enum Header {
    /// lopdf と同じに読めると言えない形。
    Unreadable,
    /// 中の物が多すぎる。
    TooMany,
}

/// `content` の頭の `first` バイトにある、番号と位置の組。lopdf の読みと同じになる
/// 形（ASCII の数字と空白と `%` の注釈）だけを読む。
fn members(content: &[u8], first: usize) -> Result<Vec<(u32, u32)>, Header> {
    let header = content
        .get(..first)
        .and_then(|header| std::str::from_utf8(header).ok())
        .ok_or(Header::Unreadable)?;
    let mut numbers = header
        .split(['\r', '\n'])
        .flat_map(|line| {
            line.split('%')
                .next()
                .unwrap_or_default()
                .split([' ', '\t', '\x0c'])
        })
        .filter(|word| !word.is_empty())
        .map(|word| {
            word.bytes()
                .all(|byte| byte.is_ascii_digit())
                .then(|| word.parse::<u32>().ok())
                .flatten()
                .ok_or(Header::Unreadable)
        });
    let mut members = Vec::new();
    // 半端な最後の 1 つは、lopdf と同じく捨てる。
    while let Some(number) = numbers.next() {
        let number = number?;
        let Some(offset) = numbers.next() else {
            break;
        };
        let offset = offset?;
        if members.len() >= MAX_MEMBERS {
            return Err(Header::TooMany);
        }
        // 中身の外を指す組は、lopdf も読まない。
        let inside = first
            .checked_add(offset as usize)
            .filter(|&at| at < content.len())
            .and_then(|at| u32::try_from(at).ok());
        if let Some(at) = inside {
            members.push((number, at));
        }
    }
    members.sort_by_key(|&(number, _)| number);
    Ok(members)
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0c)
}

fn skip_space(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at).copied().is_some_and(is_space) {
        at += 1;
    }
    at
}

/// The number written in digits at `at`, and the place after it.
fn number(bytes: &[u8], at: usize) -> Option<(u64, usize)> {
    let digits = bytes
        .get(at..)?
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    let text = std::str::from_utf8(&bytes[at..at + digits]).ok()?;
    Some((text.parse().ok()?, at + digits))
}

/// Whether `bytes` begin with the header of object `id`.
fn begins_object(bytes: &[u8], id: ObjectId) -> bool {
    (|| {
        let (number_, at) = number(bytes, 0)?;
        let (generation, at) = number(bytes, skip_space(bytes, at))?;
        let at = skip_space(bytes, at);
        Some(
            number_ == u64::from(id.0)
                && generation == u64::from(id.1)
                && bytes.get(at..)?.starts_with(b"obj"),
        )
    })() == Some(true)
}

/// The place after the end of the line at `at`, in one of the forms a cross
/// reference table takes.
fn end_of_line(bytes: &[u8], at: usize) -> Option<usize> {
    match bytes.get(at..)? {
        [b' ', b'\r' | b'\n', ..] | [b'\r', b'\n', ..] => Some(at + 2),
        [b'\r' | b'\n', ..] => Some(at + 1),
        _ => None,
    }
}

/// The place after the one space at `at`.
fn space(bytes: &[u8], at: usize) -> Option<usize> {
    (*bytes.get(at)? == b' ').then_some(at + 1)
}

fn rfind(bytes: &[u8], pattern: &[u8]) -> Option<usize> {
    bytes.windows(pattern.len()).rposition(|w| w == pattern)
}

impl<R: Read + Seek> Tail<R> {
    /// The cross reference data of the PDF that `source` holds, when it is no
    /// longer than `max_len`.
    pub(crate) fn open(mut source: R, max_len: u64) -> Option<Self> {
        let len = source.seek(SeekFrom::End(0)).ok()?;
        if len > max_len {
            return None;
        }
        let mut tail = Tail {
            source,
            len,
            read: 0,
            entries: BTreeMap::new(),
            trailer: Dictionary::new(),
            offsets: Vec::new(),
            containers: HashMap::new(),
            opened: VecDeque::new(),
            held: 0,
            unpacked: 0,
            scanned: MAX_SCANNED,
            unchecked: 0,
            streams: Vec::new(),
            lookups: 0,
            refused: HashSet::new(),
            over_budget: false,
        };
        let head = tail.bytes(0, 16)?;
        if !head.starts_with(b"%PDF-") {
            return None;
        }
        // The header must end in a line, as lopdf wants it to.
        head.iter().position(|&b| b == b'\n' || b == b'\r')?;
        let start = tail.start_of_xref()?;
        tail.sections(start)?;
        Some(tail)
    }

    /// The newest trailer.
    pub(crate) fn trailer(&self) -> &Dictionary {
        &self.trailer
    }

    /// Up to `len` bytes from `offset`.
    fn bytes(&mut self, offset: u64, len: u64) -> Option<Vec<u8>> {
        let len = len.min(self.len.checked_sub(offset)?);
        self.read = self.read.checked_add(len)?;
        // ここで止まる本は断らずに全部開く道へ回す。正しい本でも起き、開けば読める。
        if self.read > MAX_READ {
            return None;
        }
        self.source.seek(SeekFrom::Start(offset)).ok()?;
        let mut bytes = vec![0; usize::try_from(len).ok()?];
        self.source.read_exact(&mut bytes).ok()?;
        Some(bytes)
    }

    fn start_of_xref(&mut self) -> Option<u64> {
        let from = self.len.saturating_sub(2048);
        let bytes = self.bytes(from, 2048)?;
        let end = bytes.iter().rposition(|&b| !is_space(b))? + 1;
        let near = end.saturating_sub(1024);
        let eof = near + rfind(&bytes[near..end], b"%%EOF")?;
        let back = eof.checked_sub(25)?;
        let mark = back + rfind(&bytes[back..eof], b"startxref")?;
        // In lines of their own, as lopdf reads them.
        let at = end_of_line(&bytes, mark + b"startxref".len())?;
        let (start, after) = number(&bytes, at)?;
        let after = end_of_line(&bytes, after)?;
        (after == eof).then_some(start)
    }

    /// Read the section at `start` and the older ones it leads to. An entry of
    /// a newer section stands.
    fn sections(&mut self, start: u64) -> Option<()> {
        let mut seen = HashSet::new();
        let mut next = Some(start);
        while let Some(start) = next {
            // A chain that leads back ends there.
            if !seen.insert(start) {
                break;
            }
            if seen.len() > MAX_SECTIONS {
                return None;
            }
            let (entries, trailer) = if self.bytes(start, 4)? == b"xref" {
                let (mut entries, trailer) = self.table(start)?;
                // lopdf refuses a table whose trailer does not say the size.
                trailer.get(b"Size").ok()?.as_i64().ok()?;
                if let Ok(stream) = trailer.get(b"XRefStm") {
                    let at = u64::try_from(stream.as_i64().ok()?).ok()?;
                    for (id, entry) in self.stream(at)?.0 {
                        let kept = entries.entry(id).or_insert(entry);
                        if matches!(kept, Entry::Free) {
                            *kept = entry;
                        }
                    }
                }
                (entries, trailer)
            } else {
                self.stream(start)?
            };
            for (id, entry) in entries {
                self.entries.entry(id).or_insert(entry);
            }
            if self.entries.len() > MAX_ENTRIES {
                return None;
            }
            next = match trailer.get(b"Prev") {
                Ok(prev) => Some(u64::try_from(prev.as_i64().ok()?).ok()?),
                Err(_) => None,
            };
            if seen.len() == 1 {
                self.trailer = trailer;
            }
        }
        // A full load also keeps each cross reference stream as an object, under
        // the number it says it has. One that says the number of another object
        // would take its place there.
        let taken = self
            .streams
            .iter()
            .any(|&(number, at)| match self.entries.get(&number) {
                None | Some(Entry::Free) => false,
                Some(&Entry::At { offset, .. }) => offset != at,
                Some(Entry::Inside { .. }) => true,
            });
        (!taken).then_some(())
    }

    /// The classic table at `start` and the trailer after it.
    fn table(&mut self, start: u64) -> Option<(BTreeMap<u32, Entry>, Dictionary)> {
        let mut wanted = 4096;
        let (bytes, mark, end) = loop {
            let bytes = self.bytes(start, wanted)?;
            let mark = bytes.windows(7).position(|w| w == b"trailer");
            let end = mark.and_then(|mark| {
                let after = bytes[mark..].windows(9).position(|w| w == b"startxref")?;
                Some(mark + after)
            });
            if let (Some(mark), Some(end)) = (mark, end) {
                break (bytes, mark, end);
            }
            if (bytes.len() as u64) < wanted {
                return None;
            }
            wanted *= 4;
        };
        let mut entries = BTreeMap::new();
        // The table is taken only in the form lopdf reads it in.
        let mut at = end_of_line(&bytes, 4)?;
        while at < mark {
            let (first, next) = number(&bytes, at)?;
            let (count, next) = number(&bytes, space(&bytes, next)?)?;
            at = end_of_line(&bytes, next)?;
            if count > MAX_ENTRIES as u64 {
                return None;
            }
            for id in first..first.checked_add(count)? {
                let (offset, next) = number(&bytes, at)?;
                let (generation, next) = number(&bytes, space(&bytes, next)?)?;
                let next = space(&bytes, next)?;
                let entry = match bytes.get(next)? {
                    b'n' => Entry::At {
                        // lopdf reads a longer number as no entry.
                        offset: u64::from(u32::try_from(offset).ok()?),
                        generation: u16::try_from(generation).ok()?,
                    },
                    b'f' => {
                        u32::try_from(offset).ok()?;
                        u32::try_from(generation).ok()?;
                        Entry::Free
                    }
                    _ => return None,
                };
                // Two entries for one object say nothing that can be trusted.
                if entries.insert(u32::try_from(id).ok()?, entry).is_some() {
                    return None;
                }
                at = end_of_line(&bytes, next + 1)?;
            }
        }
        // lopdf reads the trailer's dictionary, as the body of an object.
        let mut body = b"1 0 obj\n".to_vec();
        body.extend_from_slice(&bytes[mark + 7..end]);
        body.extend_from_slice(b"\nendobj");
        let Object::Dictionary(trailer) = self.parse(&body).ok()?.object else {
            return None;
        };
        Some((entries, trailer))
    }

    /// The cross reference stream at `start`.
    fn stream(&mut self, start: u64) -> Option<(BTreeMap<u32, Entry>, Dictionary)> {
        let mut wanted = 4096;
        let (id, stream) = loop {
            let body = self.bytes(start, wanted)?;
            match self.parse(&body) {
                Ok(Indirect {
                    id,
                    object: Object::Stream(stream),
                    ..
                }) => break (id, stream),
                // 読んだ分が物の途中で終わっていれば、広げて読み直す。
                Ok(_) | Err(Failure::Syntax) => {}
                Err(_) => return None,
            }
            if (body.len() as u64) < wanted || wanted >= MAX_OBJECT {
                return None;
            }
            wanted *= 4;
        };
        if !stream.dict.has_type(b"XRef") {
            return None;
        }
        let data = if stream.is_compressed() {
            stream.decompressed_content_with_limit(MAX_INFLATED).ok()?
        } else {
            stream.content.clone()
        };
        let integers = |key: &[u8]| -> Option<Vec<u64>> {
            let array = stream.dict.get(key).ok()?.as_array().ok()?;
            array
                .iter()
                .map(|value| u64::try_from(value.as_i64().ok()?).ok())
                .collect()
        };
        let widths = integers(b"W")?;
        let [kind, second, third] = widths[..] else {
            return None;
        };
        if kind > 8 || second > 8 || third > 8 || kind + second + third < 3 {
            return None;
        }
        let size = u64::try_from(stream.dict.get(b"Size").ok()?.as_i64().ok()?).ok()?;
        let index = match stream.dict.has(b"Index") {
            true => integers(b"Index")?,
            false => vec![0, size],
        };
        let mut fields = data.chunks_exact((kind + second + third) as usize);
        let value = |field: &[u8]| {
            field
                .iter()
                .fold(0u64, |value, &byte| (value << 8) | u64::from(byte))
        };
        let mut entries = BTreeMap::new();
        for section in index.as_chunks::<2>().0 {
            let (first, count) = (section[0], section[1]);
            if count > MAX_ENTRIES as u64 {
                return None;
            }
            for id in first..first.checked_add(count)? {
                let field = fields.next()?;
                let (a, rest) = field.split_at(kind as usize);
                let (b, c) = rest.split_at(second as usize);
                let entry = match if kind == 0 { 1 } else { value(a) } {
                    0 => Entry::Free,
                    1 => Entry::At {
                        offset: u64::from(u32::try_from(value(b)).ok()?),
                        generation: u16::try_from(value(c)).ok()?,
                    },
                    2 => Entry::Inside {
                        container: u32::try_from(value(b)).ok()?,
                    },
                    _ => return None,
                };
                if entries.insert(u32::try_from(id).ok()?, entry).is_some() {
                    return None;
                }
            }
            if entries.len() > MAX_ENTRIES {
                return None;
            }
        }
        self.streams.push((id.0, start));
        Some((entries, stream.dict.clone()))
    }

    /// The bytes of the object that starts at `offset`: up to where the next
    /// one starts.
    fn body(&mut self, id: ObjectId, offset: u64) -> Option<Vec<u8>> {
        if self.offsets.is_empty() {
            self.offsets = self
                .entries
                .values()
                .filter_map(|entry| match *entry {
                    Entry::At { offset, .. } => Some(offset),
                    _ => None,
                })
                .collect();
            self.offsets.sort_unstable();
        }
        let after = self.offsets.partition_point(|&other| other <= offset);
        let next = self.offsets.get(after).copied().unwrap_or(self.len);
        let bytes = self.bytes(offset, next.saturating_sub(offset).min(MAX_OBJECT))?;
        begins_object(&bytes, id).then_some(bytes)
    }

    /// 物 `number` は予算に入らない。
    fn refuse(&mut self, number: u32) {
        self.refused.insert(number);
        self.over_budget = true;
    }

    /// 物 1 つ分の予算を用意して `read` を呼び、なめた分を引く。予算で解けなければ
    /// 覚える。
    fn spend<T>(
        &mut self,
        read: impl FnOnce(&mut Budget) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let mut budget = Budget {
            held: MAX_ITEM,
            scanned: self.scanned,
            unchecked: self.unchecked,
        };
        let found = read(&mut budget);
        self.scanned = budget.scanned;
        self.unchecked = budget.unchecked;
        self.over_budget |= matches!(found, Err(Failure::Held | Failure::Scanned));
        found
    }

    /// `body` の頭の物。
    fn parse(&mut self, body: &[u8]) -> Result<Indirect, Failure> {
        self.spend(|budget| pdf_parse::indirect(body, budget))
    }

    /// 表が `offset` にあると言う物 `id`。
    fn at(&mut self, id: ObjectId, offset: u64) -> Option<Object> {
        let body = self.body(id, offset)?;
        let cut = offset + (body.len() as u64) < self.len;
        match self.parse(&body) {
            // 切った中身で終わりまで分からない値は、全部開く道に任せる。
            Ok(found) => (found.id == id && (found.whole || !cut)).then_some(found.object),
            Err(failure) => {
                if failure == Failure::Held {
                    self.refuse(id.0);
                }
                None
            }
        }
    }

    /// 番号 `number` のオブジェクトストリームを展開して、位置の一覧を作る。
    fn unpack(&mut self, number: u32) -> Option<Container> {
        // A container is never inside another.
        let Entry::At { offset, generation } = *self.entries.get(&number)? else {
            return None;
        };
        let Object::Stream(mut stream) = self.at((number, generation), offset)? else {
            return None;
        };
        // 全部読むときは、この型のストリームからだけ物を取り出す。
        if !stream.dict.has_type(b"ObjStm") {
            return None;
        }
        // 延べの残りより大きくは展開しない。
        let left = MAX_UNPACKED.saturating_sub(self.unpacked);
        let limit = left.min(MAX_INFLATED);
        let mut content = if stream.is_compressed() {
            match stream.decompressed_content_with_limit(limit) {
                Ok(content) => content,
                Err(_) => {
                    if limit < MAX_INFLATED {
                        self.refuse(number);
                    }
                    return None;
                }
            }
        } else {
            std::mem::take(&mut stream.content)
        };
        // 持つ量は確保で数えるので、余りは返す。
        content.shrink_to_fit();
        if content.len() > left {
            self.refuse(number);
            return None;
        }
        self.unpacked += content.len();
        let members = if content.is_empty() {
            Vec::new()
        } else {
            let first = stream.dict.get(b"First").and_then(Object::as_i64);
            // lopdf は、数の書かれていないストリームを読まない。
            stream.dict.get(b"N").and_then(Object::as_i64).ok()?;
            match members(&content, usize::try_from(first.ok()?).ok()?) {
                Ok(members) => members,
                Err(Header::Unreadable) => return None,
                Err(Header::TooMany) => {
                    self.refuse(number);
                    return None;
                }
            }
        };
        Some(Container { content, members })
    }

    /// オブジェクトストリーム `container` の中の、番号 `number` の物。
    fn member(&mut self, container: u32, number: u32) -> Option<Object> {
        if self.refused.contains(&container) {
            return None;
        }
        if !self.containers.contains_key(&container) {
            let opened = self.unpack(container)?;
            while self.held.saturating_add(opened.size()) > MAX_HELD {
                let Some(oldest) = self.opened.pop_front() else {
                    break;
                };
                if let Some(dropped) = self.containers.remove(&oldest) {
                    self.held -= dropped.size();
                }
            }
            self.held += opened.size();
            if self.held > MAX_HELD {
                self.held -= opened.size();
                self.refuse(container);
                return None;
            }
            self.opened.push_back(container);
            self.containers.insert(container, opened);
        }
        // 解析の間は中身を外に出し、終わったら戻す。
        let held = self.containers.remove(&container)?;
        let found = self.take_member(&held, number);
        self.containers.insert(container, held);
        found
    }

    /// `held` の中の、番号 `number` の物。
    fn take_member(&mut self, held: &Container, number: u32) -> Option<Object> {
        let from = held.members.partition_point(|&(other, _)| other < number);
        let to = held.members.partition_point(|&(other, _)| other <= number);
        // 同じ番号が並べば、解ける中の最後の物が残る。
        for &(_, at) in held.members[from..to].iter().rev() {
            let rest = &held.content[at as usize..];
            match self.spend(|budget| pdf_parse::direct(rest, budget)) {
                Ok(object) => return Some(object),
                Err(Failure::Syntax) => {}
                Err(failure) => {
                    if failure == Failure::Held {
                        self.refused.insert(number);
                    }
                    return None;
                }
            }
        }
        None
    }

    /// The object `id`.
    pub(crate) fn object(&mut self, id: ObjectId) -> Option<Object> {
        // 回数で止まる本も、断らずに全部開く道へ回す。
        self.lookups += 1;
        if self.lookups > MAX_LOOKUPS || self.refused.contains(&id.0) {
            return None;
        }
        match *self.entries.get(&id.0)? {
            Entry::Free => None,
            Entry::At { offset, generation } => {
                if generation != id.1 {
                    return None;
                }
                self.at(id, offset)
            }
            // 中の物の世代は 0 である。
            Entry::Inside { container } => {
                if id.1 != 0 {
                    return None;
                }
                self.member(container, id.0)
            }
        }
    }

    /// `value`, or the object it refers to.
    pub(crate) fn resolve(&mut self, value: &Object) -> Option<Object> {
        match value {
            Object::Reference(id) => self.object(*id),
            value => Some(value.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use lopdf::{dictionary, Document, Object, ObjectId, SaveOptions, Stream};

    use super::Tail;

    fn tail(bytes: Vec<u8>) -> Tail<std::io::Cursor<Vec<u8>>> {
        Tail::open(std::io::Cursor::new(bytes), u64::MAX).unwrap()
    }

    fn saved(mut doc: Document) -> Vec<u8> {
        let tree = doc.add_object(dictionary! { "Type" => "Pages", "Count" => 0 });
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
        doc.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        bytes
    }

    fn packed(objects: Vec<Object>) -> (Vec<u8>, Vec<ObjectId>) {
        let mut doc = Document::with_version("1.7");
        let ids = objects.into_iter().map(|o| doc.add_object(o)).collect();
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog" });
        doc.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        let options = SaveOptions::builder()
            .use_object_streams(true)
            .use_xref_streams(true)
            .build();
        doc.save_with_options(&mut bytes, options).unwrap();
        (bytes, ids)
    }

    /// 番号 3 から始まる物を `content` の頭の組で指すオブジェクトストリーム 1 つの
    /// ファイル。`listed` は相互参照に載せる中の物の数。
    fn stream_of(header: &str, body: &[u8], listed: u32) -> Vec<u8> {
        let mut file = b"%PDF-1.7\n".to_vec();
        let at = file.len();
        let content = [header.as_bytes(), body].concat();
        file.extend_from_slice(
            format!(
                "1 0 obj\n<</Type/ObjStm/N 1/First {}/Length {}>>\nstream\n",
                header.len(),
                content.len()
            )
            .as_bytes(),
        );
        file.extend_from_slice(&content);
        file.extend_from_slice(b"\nendstream\nendobj\n");
        let section = file.len();
        let size = 3 + listed;
        let mut entries = Vec::new();
        entries.extend_from_slice(&[1]);
        entries.extend_from_slice(&(at as u32).to_be_bytes());
        entries.extend_from_slice(&[1]);
        entries.extend_from_slice(&(section as u32).to_be_bytes());
        for _ in 0..listed {
            entries.extend_from_slice(&[2, 0, 0, 0, 1]);
        }
        file.extend_from_slice(
            format!(
                "2 0 obj\n<</Type/XRef/Size {size}/Root 1 0 R/W[1 4 0]/Index[1 {}]/Length {}>>\nstream\n",
                2 + listed,
                entries.len()
            )
            .as_bytes(),
        );
        file.extend_from_slice(&entries);
        file.extend_from_slice(
            format!("\nendstream\nendobj\nstartxref\n{section}\n%%EOF\n").as_bytes(),
        );
        file
    }

    /// 物 1 つが予算に入らなければ、その物だけを断り、二度は読まない。
    #[test]
    fn an_object_over_the_budget_is_refused_once() {
        let large = Object::Array(vec![Object::Array(Vec::new()); 200_000]);
        let (bytes, ids) = packed(vec![large, Object::Integer(7)]);
        let mut tail = tail(bytes);
        assert!(tail.object(ids[0]).is_none());
        assert!(tail.over_budget);
        let scanned = tail.scanned;
        for _ in 0..100 {
            assert!(tail.object(ids[0]).is_none());
        }
        assert_eq!(tail.scanned, scanned);
        assert_eq!(tail.object(ids[1]), Some(Object::Integer(7)));
    }

    /// 長さ `len` の文字列 1 つを持つ、縮めたオブジェクトストリームが `count` 個の
    /// ファイルと、その文字列の番号。
    fn compressed_streams(count: u32, len: usize) -> (Vec<u8>, Vec<ObjectId>) {
        let mut file = b"%PDF-1.7\n".to_vec();
        let mut entries = Vec::new();
        let mut entry = |kind: u8, value: usize| {
            entries.push(kind);
            entries.extend_from_slice(&u32::try_from(value).unwrap().to_be_bytes());
        };
        // 番号 1 から `count` がストリーム、続く `count` 個がその中の文字列。
        for n in 1..=count {
            let header = format!("{} 0 ", count + n);
            let text = format!("({})", "a".repeat(len));
            let mut stream = Stream::new(dictionary! {}, [header.clone(), text].concat().into());
            stream.compress().unwrap();
            entry(1, file.len());
            file.extend_from_slice(
                format!(
                    "{n} 0 obj\n<</Type/ObjStm/N 1/First {}/Filter/FlateDecode/Length {}>>\nstream\n",
                    header.len(),
                    stream.content.len()
                )
                .as_bytes(),
            );
            file.extend_from_slice(&stream.content);
            file.extend_from_slice(b"\nendstream\nendobj\n");
        }
        for n in 1..=count {
            entry(2, n as usize);
        }
        let section = file.len();
        entry(1, section);
        let last = 2 * count + 1;
        file.extend_from_slice(
            format!(
                "{last} 0 obj\n<</Type/XRef/Size {}/Root 1 0 R/W[1 4 0]/Index[1 {last}]/Length {}>>\nstream\n",
                last + 1,
                entries.len()
            )
            .as_bytes(),
        );
        file.extend_from_slice(&entries);
        file.extend_from_slice(
            format!("\nendstream\nendobj\nstartxref\n{section}\n%%EOF\n").as_bytes(),
        );
        (file, (count + 1..=2 * count).map(|n| (n, 0)).collect())
    }

    /// 中身の合計が多くても、古いストリームを捨てて全部の物を返す。
    #[test]
    fn old_object_streams_make_room_for_new_ones() {
        let (bytes, ids) = compressed_streams(50, 1 << 20);
        let mut tail = tail(bytes);
        for &id in ids.iter().chain(ids.iter().take(10)) {
            assert!(tail.object(id).is_some(), "{id:?}");
            assert!(tail.held <= super::MAX_HELD, "{}", tail.held);
        }
        assert!(!tail.over_budget);
    }

    /// 読み直しは、展開した量の延べで止まる。
    #[test]
    fn inflating_again_and_again_has_a_limit() {
        let (bytes, ids) = compressed_streams(50, 1 << 20);
        let mut tail = tail(bytes);
        let found = ids
            .iter()
            .cycle()
            .take(600)
            .take_while(|&&id| tail.object(id).is_some())
            .count();
        assert!((200..300).contains(&found), "{found}");
        assert!(tail.over_budget);
        assert!(tail.unpacked <= super::MAX_UNPACKED);
    }

    /// 同じ所を指す組は、引かれた物の分しか解かない。
    #[test]
    fn only_the_object_asked_for_is_parsed() {
        let header: String = (3..2003).map(|n| format!("{n} 0 ")).collect();
        let body = format!("[{}]", " ".repeat(100_000));
        let mut tail = tail(stream_of(&header, body.as_bytes(), 2000));
        assert!(tail.object((3, 0)).is_some());
        assert!(super::MAX_SCANNED - tail.scanned < 1 << 20);
    }

    /// 何度も引けば、なめた量の予算で止まる。
    #[test]
    fn what_is_looked_through_has_a_limit() {
        let body = format!("[{}]", " ".repeat(1 << 20));
        let mut tail = tail(stream_of("3 0 ", body.as_bytes(), 1));
        let found = (0..300).filter(|_| tail.object((3, 0)).is_some()).count();
        assert!(found < 300, "{found}");
        assert!(tail.over_budget);
    }

    /// lopdf が違う読み方をし得る頭は、読めないとする（断ったことにはしない）。
    #[test]
    fn a_header_of_another_form_is_not_read() {
        for header in [
            "x 3 0 ",
            "+3 0 ",
            "3\x0b0 ",
            "3\u{a0}0 ",
            "3 4294967296 ",
            "4294967296 0 ",
        ] {
            let mut tail = tail(stream_of(header, b"(a)", 1));
            assert_eq!(tail.object((3, 0)), None, "{header:?}");
            assert!(!tail.over_budget);
        }
        let mut tail = tail(stream_of("3\t0\r\n%c\n", b"(a)", 1));
        assert!(tail.object((3, 0)).is_some());
    }

    /// 全部読むときと同じ物を返す。同じ番号が並ぶ頭と、奇数個の頭を含む。
    #[test]
    fn members_are_the_ones_lopdf_takes() {
        for (header, body) in [
            ("3 0 3 4 ", &b"(a) (b)"[..]),
            ("3 0 3 4 ", b"(a) junk"),
            ("3 0 9 ", b"(a)"),
            ("3 2 ", b"  % c\n [1 2] tail"),
            ("3 99 ", b"(a)"),
            ("3 0 ", b"   "),
        ] {
            let bytes = stream_of(header, body, 1);
            let full = Document::load_mem(&bytes).unwrap();
            let expected = full.get_object((3, 0)).ok().cloned();
            assert_eq!(tail(bytes).object((3, 0)), expected, "{header:?}");
        }
    }

    /// 同じ番号の組が多く、どれも終わりまで探してから解けないと分かる中身。なめた量の
    /// 予算で止まる。
    #[test]
    fn searching_to_the_end_in_vain_is_counted() {
        let header = "3 0 ".repeat(100_000);
        for body in ["%", "("] {
            let body = format!("{body}{}", "a".repeat(3 << 20));
            let mut tail = tail(stream_of(&header, body.as_bytes(), 1));
            assert_eq!(tail.object((3, 0)), None);
            assert!(tail.over_budget);
            assert!(tail.scanned < 4 << 20, "{}", tail.scanned);
        }
    }

    /// 取り消しは、解析をまたいで決まった量ごとに確かめる。
    #[test]
    fn cancelling_is_seen_between_short_parses() {
        let header = "3 0 ".repeat(100_000);
        for body in [")".to_string(), format!("%{}", "a".repeat(1 << 16))] {
            let mut tail = tail(stream_of(&header, body.as_bytes(), 1));
            let token = crate::CancelToken::new();
            let _watch = crate::cancel::watch(Some(&token));
            let (found, looks) = crate::cancel::tests::cancelling_at(3, || tail.object((3, 0)));
            assert_eq!(found, None);
            assert_eq!(looks, 3);
            let spent = super::MAX_SCANNED - tail.scanned;
            assert!(spent < 1 << 20, "{spent}");
        }
    }

    /// 切った中身の終わりで止まった値は返さない。全部開く道は、全部の字を読む。
    #[test]
    fn a_value_cut_off_is_not_given() {
        let mut file = b"%PDF-1.7\n".to_vec();
        let at = file.len();
        file.extend_from_slice(b"1 0 obj\n");
        let cut = usize::try_from(super::MAX_OBJECT).unwrap();
        // 読む分の終わりが、数の 2 桁目の後に来る。
        file.resize(at + cut - 2, b' ');
        file.extend_from_slice(b"12345\nendobj\n");
        let section = file.len();
        file.extend_from_slice(
            format!(
                "xref\n0 2\n0000000000 65535 f \n{at:010} 00000 n \ntrailer\n\
                 <</Size 2/Root 1 0 R>>\nstartxref\n{section}\n%%EOF\n"
            )
            .as_bytes(),
        );
        let full = Document::load_mem(&file).unwrap();
        assert_eq!(full.get_object((1, 0)).unwrap(), &Object::Integer(12345));
        assert_eq!(tail(file).object((1, 0)), None);
    }

    /// 辞書の後ろで切れた中身は、ストリームの頭かもしれないので返さない。
    #[test]
    fn a_dictionary_cut_off_before_its_stream_is_not_given() {
        let mut file = b"%PDF-1.7\n".to_vec();
        let at = file.len();
        file.extend_from_slice(b"1 0 obj\n<</Length 3>>");
        // 読む分の終わりが、`stream` の語の前に来る。
        file.resize(at + usize::try_from(super::MAX_OBJECT).unwrap(), b' ');
        file.extend_from_slice(b"stream\nabc\nendstream\nendobj\n");
        let section = file.len();
        file.extend_from_slice(
            format!(
                "xref\n0 2\n0000000000 65535 f \n{at:010} 00000 n \ntrailer\n\
                 <</Size 2/Root 1 0 R>>\nstartxref\n{section}\n%%EOF\n"
            )
            .as_bytes(),
        );
        let full = Document::load_mem(&file).unwrap();
        assert!(full.get_object((1, 0)).unwrap().as_stream().is_ok());
        assert_eq!(tail(file).object((1, 0)), None);
    }

    /// 長さの書かれていないオブジェクトストリームは、読めないとする。
    #[test]
    fn a_stream_without_its_length_is_not_read() {
        let mut bytes = stream_of("3 0 ", b"(a)", 1);
        let key = b"/Length 7";
        let at = bytes.windows(key.len()).position(|w| w == key).unwrap();
        bytes[at..at + key.len()].copy_from_slice(b"         ");
        let mut tail = tail(bytes);
        assert_eq!(tail.object((3, 0)), None);
        assert!(!tail.over_budget);
    }

    #[test]
    fn the_times_objects_are_asked_for_have_a_limit() {
        let mut doc = Document::with_version("1.7");
        let id = doc.add_object(Object::Integer(1));
        let mut tail = tail(saved(doc));
        for _ in 0..super::MAX_LOOKUPS {
            assert!(tail.object(id).is_some());
        }
        assert_eq!(tail.object(id), None);
    }
}
