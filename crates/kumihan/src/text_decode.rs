//! Decoding the bytes of a plain-text book: Aozora text, HTML, Markdown and
//! the other text formats all read their bytes through here, so it is always
//! built.

/// Decode Aozora text bytes: BOM first, then UTF-8 validity,
/// then ISO-2022-JP escape detection, else Shift_JIS.
pub fn decode_text_bytes(bytes: &[u8]) -> String {
    crate::book::guarded_default(|| {
        if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
            return String::from_utf8_lossy(rest).into_owned();
        }
        if bytes.starts_with(&[0xFF, 0xFE]) {
            return encoding_rs::UTF_16LE.decode(bytes).0.into_owned();
        }
        if bytes.starts_with(&[0xFE, 0xFF]) {
            return encoding_rs::UTF_16BE.decode(bytes).0.into_owned();
        }
        if let Ok(text) = std::str::from_utf8(bytes) {
            return text.to_string();
        }
        detect_japanese(bytes)
    })
}

/// XML の文書の字。BOM、BOM の無い UTF-16 の `<?`、XML 宣言の `encoding=` の順に見て、
/// どれも無ければ UTF-8。どれでも読めない時は `None`。
///
/// UTF-8 として正しく ASCII でない字がある文書は、宣言が別の符号を言っても UTF-8 と読む。
/// ただし宣言が 2 バイトの東アジアの符号で、ASCII でない字が全部 UTF-8 の 2 バイトの形なら、
/// 宣言の符号で読む。そのため、ASCII でない字が 2 バイトの形になる字（欧文のアクセント付き、キリル、
/// ギリシャなど）だけの UTF-8 の文書は、東アジアの符号を宣言していると取り違える。
pub(crate) fn decode_xml_bytes(mut bytes: Vec<u8>) -> Option<String> {
    let utf16 = match bytes.get(..4) {
        _ if bytes.starts_with(&[0xFF, 0xFE]) => Some(encoding_rs::UTF_16LE),
        _ if bytes.starts_with(&[0xFE, 0xFF]) => Some(encoding_rs::UTF_16BE),
        Some([b'<', 0, b'?', 0]) => Some(encoding_rs::UTF_16LE),
        Some([0, b'<', 0, b'?']) => Some(encoding_rs::UTF_16BE),
        _ => None,
    };
    if let Some(encoding) = utf16 {
        return Some(encoding.decode(&bytes).0.into_owned());
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        bytes.drain(..3);
        return String::from_utf8(bytes).ok();
    }
    if let Some(encoding) = declared_encoding(&bytes) {
        match std::str::from_utf8(&bytes) {
            Err(_) => return Some(encoding.decode(&bytes).0.into_owned()),
            Ok(_) if bytes.is_ascii() => return Some(encoding.decode(&bytes).0.into_owned()),
            Ok(text) if two_byte_east_asian(encoding) && text.chars().all(|c| c <= '\u{7ff}') => {
                let (read, _, broken) = encoding.decode(&bytes);
                if !broken {
                    return Some(read.into_owned());
                }
            }
            Ok(_) => {}
        }
    }
    String::from_utf8(bytes).ok()
}

fn two_byte_east_asian(encoding: &'static encoding_rs::Encoding) -> bool {
    [
        encoding_rs::SHIFT_JIS,
        encoding_rs::EUC_JP,
        encoding_rs::EUC_KR,
        encoding_rs::GBK,
        encoding_rs::GB18030,
        encoding_rs::BIG5,
    ]
    .contains(&encoding)
}

/// XML 宣言が言う、UTF-8 と UTF-16 のほかの符号。`REPLACEMENT` は、読み方の決まっていない古い符号の
/// 名前が指す物で、文書の全部を置き換えの字にするので、宣言が無いのと同じに扱う。
fn declared_encoding(bytes: &[u8]) -> Option<&'static encoding_rs::Encoding> {
    if !bytes.starts_with(b"<?xml") {
        return None;
    }
    let head = &bytes[..bytes.len().min(256)];
    let head = &head[..head.windows(2).position(|w| w == b"?>")?];
    let after = &head[head.windows(8).position(|w| w == b"encoding")? + 8..];
    let after = after
        .trim_ascii_start()
        .strip_prefix(b"=")?
        .trim_ascii_start();
    let (&quote, value) = after.split_first()?;
    let label = &value[..value.iter().position(|&b| b == quote)?];
    let encoding = encoding_rs::Encoding::for_label(label)?;
    let ignored = [
        encoding_rs::REPLACEMENT,
        encoding_rs::UTF_8,
        encoding_rs::UTF_16LE,
        encoding_rs::UTF_16BE,
    ];
    (!ignored.contains(&encoding)).then_some(encoding)
}

/// UTF-8 でも UTF-16 でもないバイト列を、ISO-2022-JP のエスケープがあればそれで、
/// 無ければ Shift_JIS と EUC-JP のうち文字化けの少ないほうで読む。
pub(crate) fn detect_japanese(bytes: &[u8]) -> String {
    if bytes
        .windows(3)
        .any(|w| w == [0x1B, b'$', b'B'] || w == [0x1B, b'$', b'@'])
    {
        return encoding_rs::ISO_2022_JP.decode(bytes).0.into_owned();
    }
    // Shift_JIS and EUC-JP overlap in byte ranges; decode both
    // and keep the one with fewer replacement characters.
    // Ties go to Shift_JIS (the Aozora distribution format).
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.decode(bytes);
    let (euc, _, _) = encoding_rs::EUC_JP.decode(bytes);
    // EUC-JP bytes often decode as error-free halfwidth kana
    // under Shift_JIS, so halfwidth kana count against a
    // candidate alongside replacement characters.
    let score = |text: &str| {
        text.chars()
            .map(|c| match c {
                '\u{fffd}' => 3,
                '\u{ff61}'..='\u{ff9f}' => 1,
                _ => 0,
            })
            .sum::<usize>()
    };
    if score(&euc) < score(&sjis) {
        euc.into_owned()
    } else {
        sjis.into_owned()
    }
}
