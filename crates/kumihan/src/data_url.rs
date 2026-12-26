//! `data:` の画像を、本の中の画像と同じ道で扱う。URL の全文は鍵・警告・ログに使わず、
//! 中身から決まる短い名前（`data:sha1:…`）で指す。

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

const NAME_PREFIX: &str = "data:sha1:";
/// 1 枚の展開した中身の上限。
const MAX_DECODED_BYTES: usize = 64 * 1024 * 1024;
/// 1 つの本が `data:` から展開して持つ画像の合計の上限。超えた画像は、読めない画像として扱う。
pub(crate) const MAX_BOOK_DATA_IMAGE_BYTES: usize = 256 * 1024 * 1024;

/// この型が付けた名前か。`data:` の URL は必ず `,` を含むので、URL とは取り違えない。
pub(crate) fn is_name(url: &str) -> bool {
    url.starts_with(NAME_PREFIX) && !url.contains(',')
}

/// `url` を指す名前。同じ URL には同じ名前になる。
pub(crate) fn name_of(url: &str) -> String {
    use std::fmt::Write as _;
    if is_name(url) {
        return url.to_string();
    }
    let mut name = String::from(NAME_PREFIX);
    for byte in sha1(url.as_bytes()) {
        let _ = write!(name, "{byte:02x}");
    }
    name
}

/// 1 つの本の `data:` の画像。本を写すと、写しどうしで共有する。
#[derive(Clone, Default)]
pub(crate) struct DataImages(Arc<Mutex<Store>>);

#[derive(Default)]
struct Store {
    entries: HashMap<String, Entry>,
    decoded: usize,
}

enum Entry {
    /// まだ展開していない URL。
    Pending(Arc<str>),
    /// 展開した中身。`None` は、展開できないか、上限を超えたこと。
    Decoded(Option<Arc<[u8]>>),
}

impl std::fmt::Debug for DataImages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DataImages({})", self.lock().entries.len())
    }
}

impl DataImages {
    fn lock(&self) -> MutexGuard<'_, Store> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `url` を覚えて、指す名前を返す。
    pub(crate) fn add(&self, url: &str) -> String {
        let name = name_of(url);
        if !is_name(url) {
            self.lock()
                .entries
                .entry(name.clone())
                .or_insert_with(|| Entry::Pending(url.into()));
        }
        name
    }

    /// CSS の解析で名前を付けた URL を覚える。URL は写さずに共有する。
    pub(crate) fn add_named(&self, name: &str, url: &Arc<str>) {
        let mut store = self.lock();
        if !store.entries.contains_key(name) {
            store
                .entries
                .insert(name.to_string(), Entry::Pending(Arc::clone(url)));
        }
    }

    /// 名前の指す中身。展開は 1 度だけする。
    pub(crate) fn get(&self, name: &str) -> Option<Arc<[u8]>> {
        let url = match self.lock().entries.get(name)? {
            Entry::Decoded(bytes) => return bytes.clone(),
            Entry::Pending(url) => Arc::clone(url),
        };
        // 展開は錠の外でする。
        let bytes = decode(&url);
        let mut store = self.lock();
        if let Some(Entry::Decoded(bytes)) = store.entries.get(name) {
            return bytes.clone();
        }
        let bytes: Option<Arc<[u8]>> = bytes
            .filter(|b| b.len() <= MAX_BOOK_DATA_IMAGE_BYTES.saturating_sub(store.decoded))
            .map(Arc::from);
        store.decoded += bytes.as_ref().map_or(0, |b| b.len());
        store
            .entries
            .insert(name.to_string(), Entry::Decoded(bytes.clone()));
        bytes
    }
}

/// `data:[<mediatype>][;base64],<data>` の中身。`<mediatype>` は見ない（形式はファイルの画像と
/// 同じく中身から決める）。base64 でも、`%` で書いた字は先に戻す。
pub(crate) fn decode(url: &str) -> Option<Vec<u8>> {
    let url = url.trim();
    let url: Cow<str> = if url.contains(['\t', '\n', '\r']) {
        Cow::Owned(
            url.chars()
                .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
                .collect(),
        )
    } else {
        Cow::Borrowed(url)
    };
    let (_, rest) = url.split_once(':')?;
    let (meta, payload) = rest.split_once(',')?;
    if payload.len() / 4 > MAX_DECODED_BYTES {
        return None;
    }
    let payload = percent_bytes(payload.as_bytes());
    let base64 = meta
        .rsplit_once(';')
        .is_some_and(|(_, last)| last.trim().eq_ignore_ascii_case("base64"));
    let out = if base64 {
        base64_decode(&payload)?
    } else {
        payload.into_owned()
    };
    (out.len() <= MAX_DECODED_BYTES).then_some(out)
}

fn percent_bytes(bytes: &[u8]) -> Cow<'_, [u8]> {
    if !bytes.contains(&b'%') {
        return Cow::Borrowed(bytes);
    }
    let hex = |b: Option<&u8>| b.and_then(|&b| (b as char).to_digit(16));
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if let (Some(high), Some(low)) = (hex(bytes.get(i + 1)), hex(bytes.get(i + 2))) {
                out.push((high * 16 + low) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    Cow::Owned(out)
}

fn base64_decode(input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3 + 3);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for &c in input {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => continue,
            c if c.is_ascii_whitespace() => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// SHA-1 (FIPS 180-1), implemented locally to avoid a new
/// dependency for one 20-byte key derivation.
pub(crate) fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (data.len() as u64) * 8;
    // 全体は写さず、端数と詰め物だけを別に持つ。
    let (whole, tail) = data.as_chunks::<64>();
    let mut msg = tail.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in whole.iter().chain(msg.as_chunks::<64>().0) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let tmp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = tmp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_forms_are_decoded_whatever_the_type_says() {
        for url in [
            "data:image/png;base64,aGVsbG8=",
            "data:text/plain; BASE64,aGVs\n bG8",
            "data:image/png;base64,aGVsbG8%3D",
            "DATA:,hello",
            "data:image/gif,%68ell%6F",
            "data:image/svg+xml;charset=utf-8,hello",
        ] {
            assert_eq!(decode(url).as_deref(), Some(&b"hello"[..]), "{url}");
        }
        assert_eq!(decode("data:;base64,!!"), None);
        assert_eq!(decode("data:image/png"), None);
    }

    #[test]
    fn a_name_is_short_and_is_decoded_once() {
        let images = DataImages::default();
        let name = images.add("data:,abc");
        assert_eq!(name, images.add("data:,abc"));
        assert_eq!(name, images.add(&name));
        assert!(is_name(&name) && !name.contains("abc"), "{name}");
        let first = images.get(&name).unwrap();
        assert!(Arc::ptr_eq(&first, &images.clone().get(&name).unwrap()));
        assert_eq!(images.get("data:sha1:0"), None);
    }

    #[test]
    fn images_over_the_total_of_a_book_are_left_out() {
        let images = DataImages::default();
        images.lock().decoded = MAX_BOOK_DATA_IMAGE_BYTES - 3;
        let large = images.add("data:,abcd");
        let small = images.add("data:,abc");
        assert_eq!(images.get(&large), None);
        assert_eq!(images.get(&small).as_deref(), Some(&b"abc"[..]));
    }
}
