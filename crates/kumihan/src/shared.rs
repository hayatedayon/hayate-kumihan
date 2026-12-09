//! Hayate Reader / Library shared-format compatibility.
//!
//! The book fingerprint is the identity both apps write into
//! shared records (reading state, annotations, sync), so its
//! definition is frozen: `v1:<hex length>:<FNV-1a 64 of the
//! length (8 bytes LE), the first 64 KiB and the last 64 KiB>`.
//! Files up to 128 KiB are hashed whole (head and tail never
//! overlap). This matches `shared-format/vectors/fingerprint.json`
//! in the Reader/Library repositories; changing it would detach
//! existing records from their books.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const SAMPLE_BYTES: u64 = 64 * 1024;
const VERSION: &str = "v1";

struct Fnv1a(u64);

impl Default for Fnv1a {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv1a {
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

/// Fingerprint of an in-memory byte string.
pub fn shared_book_fingerprint(bytes: &[u8]) -> String {
    let len = bytes.len() as u64;
    let mut hash = Fnv1a::default();
    hash.write(&len.to_le_bytes());
    let head = (len.min(SAMPLE_BYTES)) as usize;
    hash.write(&bytes[..head]);
    let tail = ((len - head as u64).min(SAMPLE_BYTES)) as usize;
    if tail > 0 {
        hash.write(&bytes[bytes.len() - tail..]);
    }
    format!("{VERSION}:{len:x}:{:016x}", hash.0)
}

/// Fingerprint of `len` bytes read from `reader`, reading only
/// the head and tail samples.
pub fn shared_fingerprint_of_reader(
    reader: &mut (impl Read + Seek),
    len: u64,
) -> std::io::Result<String> {
    let mut hash = Fnv1a::default();
    hash.write(&len.to_le_bytes());
    let head = len.min(SAMPLE_BYTES);
    let tail = (len - head).min(SAMPLE_BYTES);
    let mut buffer = vec![0u8; head as usize];
    reader.seek(SeekFrom::Start(0))?;
    reader.read_exact(&mut buffer)?;
    hash.write(&buffer);
    if tail > 0 {
        buffer.resize(tail as usize, 0);
        reader.seek(SeekFrom::Start(len - tail))?;
        reader.read_exact(&mut buffer)?;
        hash.write(&buffer);
    }
    Ok(format!("{VERSION}:{len:x}:{:016x}", hash.0))
}

/// Fingerprint of a file, or `None` when it cannot be read.
pub fn shared_fingerprint_of_file(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    shared_fingerprint_of_reader(&mut file, len).ok()
}

/// Whether a value read from a shared record looks like a
/// fingerprint. Values that do not are dropped, not compared.
pub fn shared_fingerprint_is_valid(fingerprint: &str) -> bool {
    let mut parts = fingerprint.split(':');
    parts.next() == Some(VERSION)
        && parts.next().is_some_and(|len| {
            !len.is_empty() && len.len() <= 16 && len.bytes().all(|b| b.is_ascii_hexdigit())
        })
        && parts
            .next()
            .is_some_and(|hash| hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        && parts.next().is_none()
}

/// File length recorded in a fingerprint, when parseable.
pub fn shared_fingerprint_length(fingerprint: &str) -> Option<u64> {
    let mut parts = fingerprint.split(':');
    if parts.next()? != VERSION {
        return None;
    }
    u64::from_str_radix(parts.next()?, 16).ok()
}

/// FNV-1a 64 of `bytes` as 16 hex digits: the shared hash used
/// for annotation file names.
pub fn shared_hash_hex(bytes: &[u8]) -> String {
    let mut hash = Fnv1a::default();
    hash.write(bytes);
    format!("{:016x}", hash.0)
}

/// Shared identifier of an Aozora text book:
/// `aozora:<title>:<author>` with surrounding whitespace
/// trimmed, empty when there is no title. Frozen like the
/// fingerprint; see shared-format/README.md.
pub fn shared_aozora_identifier(title: &str, author: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        String::new()
    } else {
        format!("aozora:{title}:{}", author.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_matches_shared_vectors() {
        // Values from shared-format/vectors/fingerprint.json.
        assert_eq!(shared_book_fingerprint(b""), "v1:0:a8c7f832281a39c5");
        assert_eq!(shared_book_fingerprint(b"hayate"), "v1:6:da01564fe7117561");
        assert_eq!(
            shared_book_fingerprint("吾輩は猫である".as_bytes()),
            "v1:15:b45851901fff1558"
        );
        let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        assert_eq!(shared_book_fingerprint(&big), "v1:493e0:cf102c54f57b9c54");
        // Only the ends count past 128 KiB.
        let mut a = vec![1u8; 400_000];
        let b = a.clone();
        a[200_000] = 2;
        assert_eq!(shared_book_fingerprint(&a), shared_book_fingerprint(&b));
        a[10] = 2;
        assert_ne!(shared_book_fingerprint(&a), shared_book_fingerprint(&b));
        assert_eq!(shared_hash_hex(b""), "cbf29ce484222325");
        assert_eq!(
            shared_hash_hex("/本/猫.epub".as_bytes()),
            "24e372dc02628e79"
        );
    }

    #[test]
    fn fingerprint_validity_matches_shared_vectors() {
        assert!(shared_fingerprint_is_valid("v1:6:da01564fe7117561"));
        assert!(shared_fingerprint_is_valid("v1:6:DA01564FE7117561"));
        assert!(!shared_fingerprint_is_valid("v1:6:da01564fe7117561:x"));
        assert!(!shared_fingerprint_is_valid("v1::da01564fe7117561"));
        assert!(!shared_fingerprint_is_valid("v2:6:da01564fe7117561"));
        assert!(!shared_fingerprint_is_valid(" v1:6:da01564fe7117561"));
        assert_eq!(
            shared_fingerprint_length("v1:493e0:cf102c54f57b9c54"),
            Some(300_000)
        );
        assert_eq!(shared_fingerprint_length("nope"), None);
    }
}
