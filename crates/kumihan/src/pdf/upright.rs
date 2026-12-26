//! PDF の表示は画像の Exif を使わないが、本に入れた JPEG は描く側が Exif の向きで
//! 回す。向きの値を「回さない」に書き換えて、PDF と同じ向きにする。

use image::metadata::Orientation;

/// JPEG の Exif の区画にある向きの値を 1 にする。画素と、ほかの区画は変えない。
/// 向きの無い物と、壊れていて読めない区画は、そのままにする。
pub(super) fn upright(jpeg: &mut [u8]) {
    if !jpeg.starts_with(&[0xff, 0xd8]) {
        return;
    }
    let mut at = 2usize;
    while let Some(&[fill, marker]) = jpeg.get(at..at + 2) {
        match (fill, marker) {
            // 区切りでない字は、復号器と同じく読み飛ばす。
            (0xff, 0xff) => at += 1,
            (0xff, 0xd9 | 0xda) => return,
            (0xff, 0x00 | 0x01 | 0xd0..=0xd8) => at += 2,
            (0xff, _) => {
                let Some(&[high, low]) = jpeg.get(at + 2..at + 4) else {
                    return;
                };
                let length = usize::from(u16::from_be_bytes([high, low]));
                let end = (at + 2 + length).min(jpeg.len());
                if marker == 0xe1 {
                    if let Some(segment) = jpeg.get_mut(at + 4..end) {
                        if segment.starts_with(b"Exif\0\0") {
                            // 値の場所は両方のバイト順で、範囲を確かめて読まれる。
                            let _ = Orientation::remove_from_exif_chunk(&mut segment[6..]);
                        }
                    }
                }
                at += 2 + length.max(2);
            }
            _ => at += 1,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
