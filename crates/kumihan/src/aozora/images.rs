//! 青空文庫の注記が指す画像。ZIP の中だけを調べ、外のファイルは読まない。

use std::collections::HashMap;
use std::io::{Read, Seek};

use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use zip::ZipArchive;

use crate::book::{BookWarningKind, Warnings};
use crate::Limit;

/// 画像 1 つの展開後の大きさの上限 (EPUB の資源 1 つの上限と同じ)
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
/// 注記が指した画像を本に持たせる量の合計の上限。超えた分は読まず、画像の代わりの表示にする
const MAX_TOTAL_IMAGE_BYTES: usize = 768 * 1024 * 1024;

/// 注記の名前として安全な ZIP の項目の名前。OS のパスとしては使わないが、危険な形は断る。
fn safe_image_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains("..")
        && !name.contains(['\\', ':'])
        && !name.chars().any(char::is_control)
        && name.split('/').all(|part| !part.is_empty() && part != ".")
}

/// 拡張子や ZIP の宣言ではなく先頭のバイトから、実行できない 4 種の画像だけを見分ける。
fn is_raster_image(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
}

/// 本の中の画像の URL。章は ZIP の最上位に置くので、項目の名前をパーセント符号化した
/// 相対の参照になる (読み込む側が復号して、項目の名前に戻す)
pub(super) fn source_of(entry: &str) -> String {
    utf8_percent_encode(entry, NON_ALPHANUMERIC).to_string()
}

pub(super) struct ZipImages<R: Read + Seek> {
    archive: ZipArchive<R>,
    directory: String,
    /// 同じ注記で何度も展開しない。無い項目と画像でない項目も覚える。
    checked: HashMap<String, Option<String>>,
    /// 確かめた画像の中身。項目の名前から
    loaded: HashMap<String, Vec<u8>>,
    total: usize,
    /// 使えなかった挿絵
    pub warnings: Warnings,
}

impl<R: Read + Seek> ZipImages<R> {
    pub fn new(archive: ZipArchive<R>, text_name: &str) -> Self {
        let directory = if safe_image_name(text_name) {
            text_name.rsplit_once('/').map_or("", |(dir, _)| dir)
        } else {
            ""
        };
        Self {
            archive,
            directory: directory.into(),
            checked: HashMap::new(),
            loaded: HashMap::new(),
            total: 0,
            warnings: Warnings::default(),
        }
    }

    /// 名前は文字列として ZIP の索引を引くだけ。`Path::join` や展開・書き出しはしない。
    /// 画像として読めた項目の名前を返す
    pub fn check(&mut self, name: &str) -> Option<String> {
        if let Some(checked) = self.checked.get(name) {
            return checked.clone();
        }
        let checked = self.check_entry(name);
        self.checked.insert(name.into(), checked.clone());
        checked
    }

    fn check_entry(&mut self, name: &str) -> Option<String> {
        if !safe_image_name(name) {
            self.warnings
                .push(BookWarningKind::ResourceUnreadable, Some(name));
            return None;
        }
        let entry_name = if self.directory.is_empty() {
            name.to_string()
        } else {
            format!("{}/{name}", self.directory)
        };
        if self.loaded.contains_key(&entry_name) {
            return Some(entry_name);
        }
        match self.read_picture(&entry_name) {
            Ok(bytes) => {
                self.total += bytes.len();
                self.loaded.insert(entry_name.clone(), bytes);
                Some(entry_name)
            }
            Err(kind) => {
                self.warnings.push(kind, Some(&entry_name));
                None
            }
        }
    }

    fn read_picture(&mut self, entry_name: &str) -> Result<Vec<u8>, BookWarningKind> {
        use BookWarningKind::{
            LimitReached, ResourceMissing, ResourceUnreadable, ResourceUnsupported,
        };
        if self.archive.index_for_name(entry_name).is_none() {
            return Err(ResourceMissing);
        }
        let mut entry = self
            .archive
            .by_name(entry_name)
            .map_err(|_| ResourceUnreadable)?;
        if entry.is_dir() {
            return Err(ResourceUnsupported);
        }
        if entry.size() > MAX_IMAGE_BYTES {
            return Err(LimitReached(Limit::EntryBytes));
        }
        // まず先頭 16 バイトだけで画像かどうかを確かめ、画像でなければ残りを展開しない。
        let mut head = [0u8; 16];
        let mut head_len = 0usize;
        while head_len < head.len() {
            let n = entry
                .read(&mut head[head_len..])
                .map_err(|_| ResourceUnreadable)?;
            if n == 0 {
                break;
            }
            head_len += n;
        }
        if !is_raster_image(&head[..head_len]) {
            return Err(ResourceUnsupported);
        }
        // 宣言を信じず、読む量で止める
        let mut bytes = head[..head_len].to_vec();
        let remaining = MAX_IMAGE_BYTES - head_len as u64;
        crate::cancel::Stoppable(&mut entry)
            .take(remaining + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| ResourceUnreadable)?;
        if bytes.len() as u64 > MAX_IMAGE_BYTES {
            return Err(LimitReached(Limit::EntryBytes));
        }
        if self.total.saturating_add(bytes.len()) > MAX_TOTAL_IMAGE_BYTES {
            return Err(LimitReached(Limit::ImageBytes));
        }
        Ok(bytes)
    }

    /// 本に持たせる画像。項目の名前から中身へ
    pub fn into_images(self) -> HashMap<String, Vec<u8>> {
        self.loaded
    }
}
