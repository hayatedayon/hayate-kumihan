//! 本の字体の圧縮した形（WOFF・WOFF2）を、ほどく。字を面ごとに分けた本の面は、初めて中身を
//! 読むときにほどく。

use std::sync::{Arc, OnceLock};

use crate::{decode_woff, decode_woff2, woff2_uncompressed_size, MAX_FONT_BYTES};

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let four = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes([four[0], four[1], four[2], four[3]]))
}

/// `bytes` の字体を使うときの大きさの上限。頭と表の目録だけから分かる。圧縮していない字体は
/// その長さ。WOFF は目録の長さから組み直す大きさ。WOFF2 は変換した表を組み直すと大きさが
/// 変わるので、頭の値の大きい方に 1/8 と 4 KiB を足す。頭を読めない字体は 0。
pub(crate) fn expanded_limit(bytes: &[u8]) -> usize {
    let limit = if bytes.starts_with(b"wOFF") {
        woff_size(bytes).unwrap_or(0)
    } else if bytes.starts_with(b"wOF2") {
        match (u32_at(bytes, 16), woff2_uncompressed_size(bytes)) {
            (Some(total), Some(tables)) => {
                let size = u64::from(total).max(tables);
                size.saturating_add(size / 8 + 4096)
                    .try_into()
                    .unwrap_or(usize::MAX)
            }
            _ => 0,
        }
    } else {
        return bytes.len();
    };
    limit.min(MAX_FONT_BYTES)
}

fn woff_size(bytes: &[u8]) -> Option<usize> {
    let tables = usize::from(u16::from_be_bytes([*bytes.get(12)?, *bytes.get(13)?]));
    let mut size = 12 + tables * 16;
    for table in 0..tables {
        let length = u32_at(bytes, 44 + table * 20 + 12)? as usize;
        size = size.saturating_add(length.checked_next_multiple_of(4)?);
    }
    Some(size)
}

/// WOFF・WOFF2 をほどく。[`expanded_limit`] より大きくなる字体は読めない。
pub(crate) fn expand(bytes: &[u8]) -> Option<Vec<u8>> {
    let sfnt = if bytes.starts_with(b"wOF2") {
        decode_woff2(bytes)?
    } else {
        decode_woff(bytes)?
    };
    (sfnt.len() <= expanded_limit(bytes)).then_some(sfnt)
}

/// 字体を面に分ける前に分かる、初めて読むときにほどける形か（字体の集まりは面の数が
/// ほどかないと分からない）。
pub(crate) fn can_wait(bytes: &[u8]) -> bool {
    (bytes.starts_with(b"wOFF") || bytes.starts_with(b"wOF2"))
        && bytes.get(4..8).is_some_and(|flavor| flavor != b"ttcf")
}

/// まだほどいていないかもしれない、本の字体 1 つ。
pub(crate) struct LazyFont {
    packed: Arc<Vec<u8>>,
    expanded: OnceLock<Option<Expanded>>,
}

struct Expanded {
    sfnt: Vec<u8>,
    family: String,
    weight: u16,
    italic: bool,
}

impl LazyFont {
    pub(crate) fn new(packed: Arc<Vec<u8>>) -> Self {
        Self {
            packed,
            expanded: OnceLock::new(),
        }
    }

    /// 字体の中の太さと斜体か。ほどく。読めない字体は `None`。
    pub(crate) fn metadata(&self) -> Option<(u16, bool)> {
        self.expanded().map(|font| (font.weight, font.italic))
    }

    /// 字体が名乗る家族名。ほどく。読めない字体は `None`。
    pub(crate) fn family(&self) -> Option<&str> {
        self.expanded().map(|font| font.family.as_str())
    }

    #[cfg(test)]
    pub(crate) fn was_expanded(&self) -> bool {
        self.expanded.get().is_some()
    }

    /// 1 度だけほどく。開くときに登録する字体と同じく、`fontdb` が面として読めるかを確かめる。
    fn expanded(&self) -> Option<&Expanded> {
        self.expanded
            .get_or_init(|| {
                let sfnt = Arc::new(expand(&self.packed)?);
                let mut scratch = fontdb::Database::new();
                let source = fontdb::Source::Binary(Arc::clone(&sfnt) as _);
                let ids = scratch.load_font_source(source);
                let face = scratch.face(*ids.first()?)?;
                let family = face.families.first()?.0.clone();
                let weight = face.weight.0;
                let italic = face.style != fontdb::Style::Normal;
                drop(scratch);
                Some(Expanded {
                    sfnt: Arc::unwrap_or_clone(sfnt),
                    family,
                    weight,
                    italic,
                })
            })
            .as_ref()
    }
}

/// データベースの面の中身。読めない字体は空で、どの読み手もその面を無い物と扱う。
impl AsRef<[u8]> for LazyFont {
    fn as_ref(&self) -> &[u8] {
        self.expanded().map_or(&[], |font| &font.sfnt)
    }
}
