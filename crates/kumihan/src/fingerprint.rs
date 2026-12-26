//! A value that tells which book a file is, made from the bytes of the file.

use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::str::FromStr;

use crate::error::{Error, Result};
use crate::fonts::{fnv1a64_update, FNV1A64_START};

/// How many bytes of each end of a file go into the hash.
const SAMPLE_BYTES: u64 = 64 * 1024;

/// Which book a file is, for keeping bookmarks and notes of it: the length of
/// the file and a hash of its two ends.
///
/// It is made from the bytes of the file as they are, without opening the book,
/// so it needs no format and works for a book that has no identifier of its
/// own. The same bytes give the same value in every version of this library and
/// on every system. A change of the definition would come as a new version in
/// front of the written value, and the ways to make version 1 would stay.
///
/// It is written `v1:<length>:<hash>`, both in hexadecimal. The hash is the
/// 64-bit FNV-1a of the length (8 bytes, little endian), the first 64 KiB and
/// the last 64 KiB. The two pieces do not overlap, so a file of 128 KiB or less
/// goes in whole. With the `serde` feature it is read and written as that
/// string.
///
/// # What changes it
///
/// A file that is rewritten, compressed again or converted to another format
/// gets another value, as its bytes differ.
///
/// The middle of a file longer than 128 KiB is not read. A change there that
/// keeps the length can leave the value as it was. In a ZIP (EPUB, CBZ) the
/// directory at the end holds a CRC of every entry, so a changed entry usually
/// shows in the last 64 KiB. It does not when the directory is longer than
/// 64 KiB and the entry is listed near its start. In a format that is not a ZIP
/// nothing at the end covers the middle.
///
/// # Not for security
///
/// Two different files with the same value can be made on purpose. Where a file
/// may not be the one it claims to be, compare the whole files.
///
/// # Example
///
/// ```
/// use hayate_kumihan::BookFingerprint;
///
/// let fingerprint = BookFingerprint::of_bytes(b"hayate");
/// let written = fingerprint.to_string();
/// assert_eq!(written, "v1:6:da01564fe7117561");
/// assert_eq!(written.parse::<BookFingerprint>()?, fingerprint);
/// # Ok::<(), hayate_kumihan::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BookFingerprint {
    len: u64,
    hash: u64,
}

impl BookFingerprint {
    /// The value of the file at `path`. At most 128 KiB of it are read.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`](crate::ErrorKind::Io) when the file cannot be read,
    /// is not a regular file, or becomes shorter while it is read.
    pub fn of_path(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        // Asked before opening: opening a pipe would wait for a writer.
        if !std::fs::metadata(path)?.is_file() {
            return Err(std::io::Error::other("not a regular file").into());
        }
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self::sample(file, len)?)
    }

    /// The value of the book `reader` holds, from its beginning to its end,
    /// wherever the reader is. At most 128 KiB are read. Pass `&mut reader` to
    /// go on using the reader, for example to open the book with
    /// [`OpenOptions::open_reader`](crate::OpenOptions::open_reader).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`](crate::ErrorKind::Io) when a read or a seek fails.
    pub fn of_reader<R: Read + Seek>(mut reader: R) -> Result<Self> {
        let len = reader.seek(SeekFrom::End(0))?;
        Ok(Self::sample(reader, len)?)
    }

    /// The value of a book held in memory.
    pub fn of_bytes(bytes: &[u8]) -> Self {
        let sample = SAMPLE_BYTES as usize;
        let head = bytes.len().min(sample);
        let tail = (bytes.len() - head).min(sample);
        let len = bytes.len() as u64;
        let mut hash = fnv1a64_update(FNV1A64_START, &len.to_le_bytes());
        hash = fnv1a64_update(hash, &bytes[..head]);
        hash = fnv1a64_update(hash, &bytes[bytes.len() - tail..]);
        Self { len, hash }
    }

    /// The length in bytes of the file the value was made from. When looking
    /// for a moved book, only files of this length need to be read.
    pub fn byte_len(&self) -> u64 {
        self.len
    }

    /// The value of the `len` bytes of `reader`.
    fn sample(mut reader: impl Read + Seek, len: u64) -> std::io::Result<Self> {
        let head = len.min(SAMPLE_BYTES);
        let tail = (len - head).min(SAMPLE_BYTES);
        let mut hash = fnv1a64_update(FNV1A64_START, &len.to_le_bytes());
        let mut buffer = [0; 8 * 1024];
        for (start, mut left) in [(0, head), (len - tail, tail)] {
            reader.seek(SeekFrom::Start(start))?;
            while left > 0 {
                let piece = &mut buffer[..left.min(8 * 1024) as usize];
                reader.read_exact(piece)?;
                hash = fnv1a64_update(hash, piece);
                left -= piece.len() as u64;
            }
        }
        Ok(Self { len, hash })
    }
}

impl fmt::Display for BookFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v1:{:x}:{:016x}", self.len, self.hash)
    }
}

/// Reads what [`Display`](fmt::Display) writes. The hexadecimal digits may be
/// in either case.
///
/// The error is [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported) for a
/// version this library does not know, and
/// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) for anything
/// else that is not a value.
impl FromStr for BookFingerprint {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let not_a_value =
            || Error::invalid_input("a book fingerprint is written v1:<length>:<hash>");
        // `from_str_radix` alone would take a sign.
        let number = |digits: &str, shortest: usize| {
            let valid = (shortest..=16).contains(&digits.len())
                && digits.bytes().all(|b| b.is_ascii_hexdigit());
            valid
                .then(|| u64::from_str_radix(digits, 16).ok())
                .flatten()
                .ok_or_else(not_a_value)
        };
        let (version, rest) = text.split_once(':').ok_or_else(not_a_value)?;
        if version != "v1" {
            let number = version.strip_prefix('v').unwrap_or_default();
            return Err(
                if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) {
                    Error::unsupported("book fingerprint version")
                } else {
                    not_a_value()
                },
            );
        }
        let (len, hash) = rest.split_once(':').ok_or_else(not_a_value)?;
        Ok(Self {
            len: number(len, 1)?,
            hash: number(hash, 16)?,
        })
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for BookFingerprint {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for BookFingerprint {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}
