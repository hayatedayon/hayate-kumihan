//! The few objects of a PDF that its facts are in, found through the cross
//! reference data at the end of the file, without reading the rest.
//!
//! Only the way from the end of the file to an object is followed here. What
//! an object says is read by lopdf, from that object's own bytes, so a value
//! means what it means to a full load. Anything that is not of the plain
//! shape is `None`, and the caller then reads the whole file.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};

use lopdf::{Dictionary, Document, LoadOptions, Object, ObjectId, ObjectStream, Stream};

/// The most read from the file in all.
const MAX_READ: u64 = 16 * 1024 * 1024;
/// The most read of one object.
const MAX_OBJECT: u64 = 4 * 1024 * 1024;
/// The most a compressed stream may grow to.
const MAX_INFLATED: usize = 16 * 1024 * 1024;
/// The most that the object streams kept may hold in all, once inflated.
const MAX_HELD: usize = 32 * 1024 * 1024;
/// The most objects parsed together when reading ahead.
const BATCH: usize = 64;
/// The most objects read ahead and not yet asked for.
const MAX_KEPT: usize = 4096;
/// The most times an object is asked for.
const MAX_LOOKUPS: usize = 200_000;
/// The most objects looked at to find a batch.
const WINDOW: usize = 4 * BATCH;
/// The longest object read ahead: the dictionaries of pages and of an outline
/// are short, and what is longer is read when it is asked for.
const MAX_AHEAD: u64 = 2048;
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

/// The cross reference data of a file, and the file to read objects from.
pub(crate) struct Tail<R> {
    source: R,
    len: u64,
    read: u64,
    header: Vec<u8>,
    entries: BTreeMap<u32, Entry>,
    trailer: Dictionary,
    /// 表にある物の始まりの位置を小さい順に並べた物。物を読むときに作る。
    offsets: Vec<u64>,
    /// 一度開いたオブジェクトストリームの中身。
    containers: HashMap<u32, ObjectStream>,
    /// `containers` に持っている中身の、元のストリームの展開後の大きさの和。
    held: usize,
    /// 読んだ相互参照ストリームの番号と位置。
    streams: Vec<(u32, u64)>,
    /// [`Tail::read_ahead`] の後の、位置の順に並べた短い物の番号。空なら先読みしない。
    order: Vec<(u64, u32, u16)>,
    /// 先読みして解析した物。
    ahead: HashMap<ObjectId, Object>,
    /// 一度まとめて解析した物。二度は先読みしない。
    parsed: HashSet<ObjectId>,
    /// [`Tail::object`] を呼んだ回数。
    lookups: usize,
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

/// Whether the content of `stream` is the bytes its own length says, with its
/// end right after them in `body`. lopdf finds the end of a stream of a wrong
/// length in some readings and not in others, and then says the length it
/// found, so the length is taken from the bytes.
fn exact(stream: &Stream, body: &[u8]) -> bool {
    (|| {
        let mut start = body.windows(6).position(|w| w == b"stream")?;
        let dictionary = &body[..start];
        let key = rfind(dictionary, b"/Length")? + b"/Length".len();
        let (length, after) = number(dictionary, skip_space(dictionary, key))?;
        // A number on its own, not the start of a reference.
        if !matches!(dictionary.get(skip_space(dictionary, after))?, b'/' | b'>') {
            return None;
        }
        start += b"stream".len();
        start += usize::from(body.get(start) == Some(&b'\r'));
        start += usize::from(body.get(start) == Some(&b'\n'));
        let end = start.checked_add(usize::try_from(length).ok()?)?;
        let after = skip_space(body, end);
        Some(
            body.get(start..end)? == stream.content && body.get(after..)?.starts_with(b"endstream"),
        )
    })() == Some(true)
}

fn rfind(bytes: &[u8], pattern: &[u8]) -> Option<usize> {
    bytes.windows(pattern.len()).rposition(|w| w == pattern)
}

/// Whether `body` reaches its `endobj` outside any string and comment, so that
/// it reads the same with other objects after it as with what follows it in the
/// file.
fn closed(body: &[u8]) -> bool {
    let mut depth = 0usize;
    let mut at = 0;
    while at < body.len() {
        match body[at] {
            b'\\' if depth > 0 => at += 1,
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b'%' if depth == 0 => {
                while at + 1 < body.len() && !matches!(body[at + 1], b'\r' | b'\n') {
                    at += 1;
                }
            }
            b'e' if depth == 0 && body[at..].starts_with(b"endobj") => return true,
            _ => {}
        }
        at += 1;
    }
    false
}

/// The numbers of the empty catalog and page tree put in the files made up
/// here. lopdf reads a file whose page tree it cannot find a second time.
const CATALOG: u32 = 4_000_000_000;
const TREE: u32 = CATALOG + 1;

/// A file of the objects `bodies`, read by lopdf.
fn made_up<'a>(
    header: &[u8],
    bodies: impl IntoIterator<Item = (ObjectId, &'a [u8])>,
) -> Option<Document> {
    let catalog = format!("{CATALOG} 0 obj\n<</Type/Catalog/Pages {TREE} 0 R>>\nendobj");
    let tree = format!("{TREE} 0 obj\n<</Type/Pages/Kids[]/Count 0>>\nendobj");
    let mut file = header.to_vec();
    let mut table = String::from("xref\n0 1\n0000000000 65535 f \n");
    let own = [
        ((CATALOG, 0), catalog.as_bytes()),
        ((TREE, 0), tree.as_bytes()),
    ];
    // この 2 つを先に置く。壊れた物が後ろを飲み込んでも、木は読める。
    let mut add = |id: ObjectId, body: &[u8]| {
        table.push_str(&format!("{} 1\n{:010} {:05} n \n", id.0, file.len(), id.1));
        file.extend_from_slice(body);
        file.push(b'\n');
    };
    own.into_iter().for_each(|(id, body)| add(id, body));
    bodies.into_iter().for_each(|(id, body)| add(id, body));
    let xref = file.len();
    table.push_str(&format!(
        "trailer\n<</Size {}/Root {CATALOG} 0 R>>\nstartxref\n{xref}\n%%EOF\n",
        TREE + 1
    ));
    file.extend_from_slice(table.as_bytes());
    load(&file)
}

/// The document that holds nothing but `body`, the bytes of object `id`, as
/// lopdf reads it.
fn read_alone(header: &[u8], body: &[u8], id: ObjectId) -> Option<Document> {
    if id.0 >= CATALOG {
        return None;
    }
    made_up(header, [(id, body)])
}

/// `file` as lopdf reads it.
fn load(file: &[u8]) -> Option<Document> {
    let options = LoadOptions {
        max_decompressed_size: Some(MAX_INFLATED),
        ..LoadOptions::default()
    };
    Document::load_mem_with_options(file, options).ok()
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
            header: Vec::new(),
            entries: BTreeMap::new(),
            trailer: Dictionary::new(),
            offsets: Vec::new(),
            containers: HashMap::new(),
            held: 0,
            streams: Vec::new(),
            order: Vec::new(),
            ahead: HashMap::new(),
            parsed: HashSet::new(),
            lookups: 0,
        };
        let head = tail.bytes(0, 16)?;
        if !head.starts_with(b"%PDF-") {
            return None;
        }
        let end_of_line = head.iter().position(|&b| b == b'\n' || b == b'\r')?;
        tail.header = head[..end_of_line].to_vec();
        tail.header.push(b'\n');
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
        let document = read_alone(&self.header, &body, (1, 0))?;
        let trailer = document.get_object((1, 0)).ok()?.as_dict().ok()?.clone();
        Some((entries, trailer))
    }

    /// The cross reference stream at `start`.
    fn stream(&mut self, start: u64) -> Option<(BTreeMap<u32, Entry>, Dictionary)> {
        // The stream says its own length, which is not known before it is read.
        let mut wanted = 4096;
        let (document, id, body) = loop {
            let bytes = self.bytes(start, wanted)?;
            let (number_, at) = number(&bytes, 0)?;
            let (generation, _) = number(&bytes, skip_space(&bytes, at))?;
            let id = (
                u32::try_from(number_).ok()?,
                u16::try_from(generation).ok()?,
            );
            if !begins_object(&bytes, id) {
                return None;
            }
            let found = read_alone(&self.header, &bytes, id).filter(|document| {
                document
                    .get_object(id)
                    .and_then(Object::as_stream)
                    .is_ok_and(|stream| !stream.content.is_empty())
            });
            if let Some(document) = found {
                break (document, id, bytes);
            }
            if (bytes.len() as u64) < wanted || wanted >= MAX_OBJECT {
                return None;
            }
            wanted *= 4;
        };
        let stream = document.get_object(id).ok()?.as_stream().ok()?;
        if !stream.dict.has_type(b"XRef") || !exact(stream, &body) {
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

    /// Many objects are to be asked for: from now on the short objects that
    /// follow one in the file are parsed with it, once for all of them.
    pub(crate) fn read_ahead(&mut self) {
        self.order = self
            .entries
            .iter()
            .filter_map(|(&id, entry)| match *entry {
                Entry::At { offset, generation } => Some((offset, id, generation)),
                _ => None,
            })
            .collect();
        self.order.sort_unstable();
    }

    /// The object `id` at `offset` and the short objects after it, parsed as
    /// one file and kept. `None` leaves `id` to be read alone.
    fn batch(&mut self, id: ObjectId, offset: u64) -> Option<Object> {
        let start = self.order.partition_point(|&(other, _, _)| other < offset);
        let mut taken: Vec<(ObjectId, Vec<u8>)> = Vec::new();
        for index in start..self.order.len().min(start.saturating_add(WINDOW)) {
            let (at, number, generation) = self.order[index];
            let other = (number, generation);
            let next = self.order.get(index + 1).map_or(self.len, |next| next.0);
            if other != id
                && (next.saturating_sub(at) > MAX_AHEAD
                    || self.parsed.contains(&other)
                    || self.ahead.len() + taken.len() >= MAX_KEPT)
            {
                continue;
            }
            match self.body(other, at) {
                // ストリームは展開が重いので、引かれるまで読まない。
                Some(body) if other != id && body.windows(6).any(|w| w == b"stream") => {
                    self.parsed.insert(other);
                }
                // 閉じていない物は、後ろに何を置くかで読み方が変わる。
                Some(body) if number < CATALOG && closed(&body) => taken.push((other, body)),
                _ if other == id => return None,
                _ => {}
            }
            if taken.len() >= BATCH {
                break;
            }
        }
        let bodies = taken.iter().map(|(other, body)| (*other, body.as_slice()));
        let mut document = made_up(&self.header, bodies)?;
        for (other, _) in taken {
            self.parsed.insert(other);
            if let Some(object) = document.objects.remove(&other) {
                self.ahead.insert(other, object);
            }
        }
        self.ahead.remove(&id)
    }

    /// The object stream `container`, read once and kept.
    fn container(&mut self, container: u32) -> Option<&ObjectStream> {
        if !self.containers.contains_key(&container) {
            // A container is never inside another.
            let Entry::At { offset, generation } = *self.entries.get(&container)? else {
                return None;
            };
            let outer = (container, generation);
            let body = self.body(outer, offset)?;
            let document = read_alone(&self.header, &body, outer)?;
            let stream = document.get_object(outer).ok()?.as_stream().ok()?;
            // 全部読むときは、この型のストリームからだけ物を取り出す。
            let kind = stream.dict.get(b"Type").and_then(Object::as_name);
            if kind.ok() != Some(b"ObjStm".as_slice()) || !exact(stream, &body) {
                return None;
            }
            let size = if stream.is_compressed() {
                stream
                    .decompressed_content_with_limit(MAX_INFLATED)
                    .ok()?
                    .len()
            } else {
                stream.content.len()
            };
            self.held = self.held.checked_add(size)?;
            if self.held > MAX_HELD {
                return None;
            }
            let objects = ObjectStream::new_with_limit(stream, Some(MAX_INFLATED)).ok()?;
            self.containers.insert(container, objects);
        }
        self.containers.get(&container)
    }

    /// The object `id`.
    pub(crate) fn object(&mut self, id: ObjectId) -> Option<Object> {
        self.lookups += 1;
        if self.lookups > MAX_LOOKUPS {
            return None;
        }
        match *self.entries.get(&id.0)? {
            Entry::Free => None,
            Entry::At { offset, generation } => {
                if generation != id.1 {
                    return None;
                }
                // 一度返した物は持たない。同じ物をもう一度引くことはまれである。
                if let Some(object) = self.ahead.remove(&id) {
                    return Some(object);
                }
                if !self.order.is_empty() {
                    if let Some(object) = self.batch(id, offset) {
                        return Some(object);
                    }
                }
                let body = self.body(id, offset)?;
                let document = read_alone(&self.header, &body, id)?;
                document.get_object(id).ok().cloned()
            }
            Entry::Inside { container } => self.container(container)?.objects.get(&id).cloned(),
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
    use lopdf::{dictionary, Document, Object, Stream};

    use super::Tail;

    fn saved(mut doc: Document) -> Vec<u8> {
        let tree = doc.add_object(dictionary! { "Type" => "Pages", "Count" => 0 });
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
        doc.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn what_was_read_ahead_and_given_is_not_read_ahead_again() {
        let mut doc = Document::with_version("1.7");
        let ids: Vec<_> = (0..300)
            .map(|n| doc.add_object(dictionary! { "N" => n }))
            .collect();
        let mut tail = Tail::open(std::io::Cursor::new(saved(doc)), u64::MAX).unwrap();
        tail.read_ahead();
        for (n, &id) in ids.iter().enumerate().rev() {
            let object = tail.object(id).unwrap();
            let got = object.as_dict().unwrap().get(b"N").unwrap();
            assert_eq!(got.as_i64().unwrap(), n as i64);
        }
        // 残るのは、一度も引いていないカタログとページの木だけである。
        assert!(tail.ahead.len() <= 2, "{} read again", tail.ahead.len());
    }

    #[test]
    fn a_stream_passed_over_is_not_looked_at_again() {
        let mut doc = Document::with_version("1.7");
        let first = doc.add_object(Object::Integer(1));
        let stream = doc.add_object(Stream::new(dictionary! {}, b"abc".to_vec()));
        let mut tail = Tail::open(std::io::Cursor::new(saved(doc)), u64::MAX).unwrap();
        tail.read_ahead();
        tail.object(first).unwrap();
        assert!(tail.parsed.contains(&stream));
    }

    #[test]
    fn what_is_read_ahead_and_not_asked_for_has_a_limit() {
        let mut doc = Document::with_version("1.7");
        let ids: Vec<_> = (0..20_000)
            .map(|n| doc.add_object(dictionary! { "N" => n }))
            .collect();
        let mut tail = Tail::open(std::io::Cursor::new(saved(doc)), u64::MAX).unwrap();
        tail.read_ahead();
        for &id in ids.iter().step_by(super::BATCH) {
            tail.object(id).unwrap();
        }
        assert!(
            tail.ahead.len() <= super::MAX_KEPT,
            "{} kept",
            tail.ahead.len()
        );
    }

    #[test]
    fn the_times_objects_are_asked_for_have_a_limit() {
        let mut doc = Document::with_version("1.7");
        let id = doc.add_object(Object::Integer(1));
        let mut tail = Tail::open(std::io::Cursor::new(saved(doc)), u64::MAX).unwrap();
        for _ in 0..super::MAX_LOOKUPS {
            assert!(tail.object(id).is_some());
        }
        assert_eq!(tail.object(id), None);
    }

    #[test]
    fn an_object_is_closed_when_its_end_is_outside_strings() {
        for body in [
            "1 0 obj\n<</T (a\\)b (c) d)>>\nendobj",
            "1 0 obj % (\n[1 2]\nendobj\nxref",
        ] {
            assert!(super::closed(body.as_bytes()), "{body}");
        }
        for body in [
            "1 0 obj\n(abc\nendobj\n",
            "1 0 obj\n<</T (a\\)>>\nendobj",
            "1 0 obj 1",
        ] {
            assert!(!super::closed(body.as_bytes()), "{body}");
        }
    }

    #[test]
    fn streams_are_not_read_ahead() {
        let mut doc = Document::with_version("1.7");
        let first = doc.add_object(Object::Integer(1));
        let stream = doc.add_object(Stream::new(dictionary! {}, b"abc".to_vec()));
        let mut tail = Tail::open(std::io::Cursor::new(saved(doc)), u64::MAX).unwrap();
        tail.read_ahead();
        tail.object(first).unwrap();
        assert!(!tail.ahead.contains_key(&stream));
        assert!(tail.object(stream).unwrap().as_stream().is_ok());
    }
}
