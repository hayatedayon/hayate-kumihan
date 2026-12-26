//! `BookFingerprint`: the values it gives, how it is written and read, and
//! what changes it.

use std::io::{Cursor, Read, Seek, SeekFrom, Write};

use hayate_kumihan::{BookFingerprint, ErrorKind};

/// `length` bytes whose byte `i` is `(i * mul + add) % modulus`, with the
/// bytes of `set` written over them.
fn pattern(length: usize, mul: usize, add: usize, modulus: usize, set: &[(usize, u8)]) -> Vec<u8> {
    let mut bytes: Vec<u8> = (0..length)
        .map(|i| ((i * mul + add) % modulus) as u8)
        .collect();
    for &(position, value) in set {
        bytes[position] = value;
    }
    bytes
}

fn known_values() -> Vec<(&'static str, Vec<u8>, &'static str)> {
    vec![
        ("empty", pattern(0, 1, 0, 251, &[]), "v1:0:a8c7f832281a39c5"),
        (
            "one byte",
            pattern(1, 1, 0, 251, &[]),
            "v1:1:529a2cdc8ff533ac",
        ),
        (
            "text hayate",
            "hayate".as_bytes().to_vec(),
            "v1:6:da01564fe7117561",
        ),
        (
            "text japanese",
            "吾輩は猫である".as_bytes().to_vec(),
            "v1:15:b45851901fff1558",
        ),
        (
            "one byte less than 64 KiB",
            pattern(65_535, 1, 0, 251, &[]),
            "v1:ffff:5066263266145b4a",
        ),
        (
            "exactly 64 KiB",
            pattern(65_536, 1, 0, 251, &[]),
            "v1:10000:2971e109e95d3949",
        ),
        (
            "one byte more than 64 KiB",
            pattern(65_537, 1, 0, 251, &[]),
            "v1:10001:c56d47a4aaf42e77",
        ),
        (
            "head and a short tail (tail 34464 bytes)",
            pattern(100_000, 1, 0, 251, &[]),
            "v1:186a0:2900ec3c66927bd7",
        ),
        (
            "one byte less than 128 KiB",
            pattern(131_071, 1, 0, 251, &[]),
            "v1:1ffff:90ffce79486d4980",
        ),
        (
            "exactly 128 KiB: head and tail just touch",
            pattern(131_072, 1, 0, 251, &[]),
            "v1:20000:a15bf62bbc4c3052",
        ),
        (
            "one byte more than 128 KiB: one byte is skipped",
            pattern(131_073, 1, 0, 251, &[]),
            "v1:20001:9ded5c034104b34e",
        ),
        (
            "192 KiB",
            pattern(196_608, 1, 0, 251, &[]),
            "v1:30000:b352002ca0aa497e",
        ),
        (
            "300000 bytes",
            pattern(300_000, 1, 0, 251, &[]),
            "v1:493e0:cf102c54f57b9c54",
        ),
        (
            "1 MiB and 17 bytes",
            pattern(1_048_593, 1, 0, 251, &[]),
            "v1:100011:67e4d24ddd15786d",
        ),
        (
            "another byte pattern, 200000 bytes",
            pattern(200_000, 7, 3, 256, &[]),
            "v1:30d40:4ae27aa2987946ad",
        ),
        (
            "all zero, 200000 bytes",
            pattern(200_000, 0, 0, 1, &[]),
            "v1:30d40:346bbb8b3da146ad",
        ),
        (
            "all zero, 200001 bytes (only the length differs)",
            pattern(200_001, 0, 0, 1, &[]),
            "v1:30d41:fb420d1bd98e15d0",
        ),
        (
            "400000 bytes, untouched",
            pattern(400_000, 1, 0, 251, &[]),
            "v1:61a80:7aa40011a9be94cd",
        ),
        (
            "400000 bytes, last byte of the head changed",
            pattern(400_000, 1, 0, 251, &[(65535, 1)]),
            "v1:61a80:4196634379b947be",
        ),
        (
            "400000 bytes, first unsampled byte changed",
            pattern(400_000, 1, 0, 251, &[(65536, 1)]),
            "v1:61a80:7aa40011a9be94cd",
        ),
        (
            "400000 bytes, last unsampled byte changed",
            pattern(400_000, 1, 0, 251, &[(334463, 1)]),
            "v1:61a80:7aa40011a9be94cd",
        ),
        (
            "400000 bytes, first byte of the tail changed",
            pattern(400_000, 1, 0, 251, &[(334464, 1)]),
            "v1:61a80:19cb58fcecdbffa4",
        ),
        (
            "400000 bytes, last byte changed",
            pattern(400_000, 1, 0, 251, &[(399999, 1)]),
            "v1:61a80:7aa46311a9bf3d06",
        ),
        (
            "131073 bytes, the skipped byte changed",
            pattern(131_073, 1, 0, 251, &[(65536, 1)]),
            "v1:20001:9ded5c034104b34e",
        ),
        (
            "131073 bytes, the first byte of the tail changed",
            pattern(131_073, 1, 0, 251, &[(65537, 1)]),
            "v1:20001:547dda452c577281",
        ),
        (
            "131072 bytes, the first byte of the tail changed",
            pattern(131_072, 1, 0, 251, &[(65536, 1)]),
            "v1:20000:cbe2a06d5ef897aa",
        ),
        (
            "100000 bytes, a byte in the overlap region",
            pattern(100_000, 1, 0, 251, &[(70000, 1)]),
            "v1:186a0:fcc1baee3b138598",
        ),
    ]
}

#[test]
fn the_values_of_version_1_do_not_change() {
    let dir = tempfile_dir("values");
    let path = dir.join("book.bin");
    for (name, bytes, expected) in known_values() {
        let from_bytes = BookFingerprint::of_bytes(&bytes);
        assert_eq!(from_bytes.to_string(), expected, "{name}");
        assert_eq!(from_bytes.byte_len(), bytes.len() as u64, "{name}");

        // Where the reader stands does not matter.
        let mut reader = Cursor::new(&bytes);
        reader
            .seek(SeekFrom::Start(bytes.len() as u64 / 2))
            .unwrap();
        assert_eq!(
            BookFingerprint::of_reader(&mut reader).unwrap(),
            from_bytes,
            "{name}"
        );

        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(
            BookFingerprint::of_path(&path).unwrap(),
            from_bytes,
            "{name}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A reader that gives a few bytes at a time.
struct Trickle(Cursor<Vec<u8>>);

impl Read for Trickle {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(7);
        self.0.read(&mut buf[..n])
    }
}

impl Seek for Trickle {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.0.seek(to)
    }
}

#[test]
fn a_reader_that_reads_in_small_pieces_gives_the_same_value() {
    let bytes = pattern(300_000, 1, 0, 251, &[]);
    let read = BookFingerprint::of_reader(Trickle(Cursor::new(bytes.clone()))).unwrap();
    assert_eq!(read, BookFingerprint::of_bytes(&bytes));
}

#[test]
fn a_written_value_is_read_back() {
    for (text, length) in [
        ("v1:0:a8c7f832281a39c5", 0),
        ("v1:6:da01564fe7117561", 6),
        ("v1:493e0:cf102c54f57b9c54", 300000),
        ("v1:ffffffffffffffff:0123456789abcdef", 18446744073709551615),
        ("v1:6:DA01564FE7117561", 6),
    ] {
        let value: BookFingerprint = text.parse().unwrap();
        assert_eq!(value.byte_len(), length, "{text}");
        assert_eq!(value.to_string(), text.to_ascii_lowercase());
    }
}

#[test]
fn what_is_not_a_value_is_refused() {
    for text in [
        "v1:6:da01564fe7117561:x",
        "v1:6:da01564fe711756",
        "v1:6:da01564fe71175611",
        "v1:6:da01564fe711756g",
        "v1::da01564fe7117561",
        "v1:6",
        "v1:",
        "v1",
        "v1:10000000000000000:da01564fe7117561",
        "v1:g:da01564fe7117561",
        "V1:6:da01564fe7117561",
        " v1:6:da01564fe7117561",
        "v1:6:da01564fe7117561 ",
        "",
        "nope",
        "v1:+6:da01564fe7117561",
        "v1:6:+a01564fe7117561",
        "v:6:da01564fe7117561",
    ] {
        let error = text.parse::<BookFingerprint>().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{text:?}");
    }
    // A version that this library does not know.
    let error = "v2:6:da01564fe7117561"
        .parse::<BookFingerprint>()
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported);
}

#[test]
fn what_is_not_a_readable_file_is_an_io_error() {
    let dir = tempfile_dir("errors");
    for path in [dir.clone(), dir.join("missing.epub")] {
        let error = BookFingerprint::of_path(&path).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Io, "{path:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A ZIP of four stored entries of 100 KiB, with one byte of the second
/// entry set to `marker`.
fn zip_with(marker: u8) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for entry in 0..4 {
        let mut body = vec![b'a'; 100 * 1024];
        if entry == 1 {
            body[50 * 1024] = marker;
        }
        zip.start_file(format!("{entry}.xhtml"), options).unwrap();
        zip.write_all(&body).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn a_zip_changed_in_the_middle_gets_another_value() {
    let before = zip_with(b'a');
    let after = zip_with(b'b');
    assert_eq!(before.len(), after.len());
    // The changed data itself lies in the part that is not read; the directory
    // at the end, which holds the CRC of every entry, is what differs there.
    let changed = before.iter().zip(&after).position(|(a, b)| a != b).unwrap();
    assert!(changed > 64 * 1024 && changed < before.len() - 64 * 1024);
    assert_ne!(
        BookFingerprint::of_bytes(&before),
        BookFingerprint::of_bytes(&after)
    );
}

#[cfg(feature = "serde")]
#[test]
fn serde_writes_a_value_as_a_string() {
    let value = BookFingerprint::of_bytes(b"hayate");
    let json = serde_json::to_string(&value).unwrap();
    assert_eq!(json, "\"v1:6:da01564fe7117561\"");
    assert_eq!(
        serde_json::from_str::<BookFingerprint>(&json).unwrap(),
        value
    );
    assert!(serde_json::from_str::<BookFingerprint>("\"v1:6\"").is_err());
}

fn tempfile_dir(name: &str) -> std::path::PathBuf {
    let dir =
        std::env::temp_dir().join(format!("kumihan-fingerprint-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
