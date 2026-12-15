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
