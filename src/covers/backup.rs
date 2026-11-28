//! 原封面的備份：`backups/covers/<ImageId 的雜湊>/`，裡面是 `book.txt`（ContentID、ImageId、備份時間）
//! 與換封面前就存在的快取檔（`<種類>.parsed`），檔案 0600。
//!
//! 每本書只留一份：第一次換封面時建立，之後再換不覆蓋（裡面一直是 Kobo 產生的原封面），還原成功後刪掉。
//! 先寫到 `<名稱>.partial` 再 rename，資料夾存在就代表備份完整。

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use jiff::ZonedDateTime;
use sha2::{Digest, Sha256};

use super::{CacheKind, cache_path};
use crate::device::layout::sidecar;

pub const COVERS_BACKUP_DIR: &str = "covers";
const BOOK_FILE: &str = "book.txt";
const PARTIAL_SUFFIX: &str = ".partial";
const CACHE_SUFFIX: &str = ".parsed";
const CONTENT_ID_KEY: &str = "ContentID=";
const TIME_KEY: &str = "備份時間=";
const TIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S";
/// 資料夾名稱用 `ImageId` 的 SHA-256 前 8 個位元組（16 個十六進位字）：`ImageId` 本身可能超過檔名長度上限
const NAME_BYTES: usize = 8;
const FILE_MODE: u32 = 0o600;
const DIRECTORY_MODE: u32 = 0o700;

/// 一本書的原封面備份
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverBackup {
    pub directory: PathBuf,
    /// 備份時間（當地時間）
    pub created: String,
    /// 換封面前就存在、有備份的種類（讀備份時記下，還原刪掉備份之後還用得到）
    kinds: Vec<CacheKind>,
}

impl CoverBackup {
    /// 換封面前就存在的這種快取檔的備份；當時不存在時是 None
    pub fn file(&self, kind: CacheKind) -> Option<PathBuf> {
        self.kinds.contains(&kind).then(|| backup_file(&self.directory, kind))
    }
}

fn backup_file(directory: &Path, kind: CacheKind) -> PathBuf {
    directory.join(format!("{}{CACHE_SUFFIX}", kind.name()))
}

pub fn backup_location(root: &Path, image_id: &str) -> PathBuf {
    let mut name = String::new();
    for byte in Sha256::digest(image_id.as_bytes()).iter().take(NAME_BYTES) {
        write!(name, "{byte:02x}").unwrap_or_default();
    }
    root.join(name)
}

/// 讀這本書的備份；不存在或不是這本書的（`book.txt` 的 `ContentID` 不同）是 None
pub fn find_backup(root: &Path, image_id: &str, content_id: &str) -> Option<CoverBackup> {
    let directory = backup_location(root, image_id);
    let text = fs::read_to_string(directory.join(BOOK_FILE)).ok()?;
    let value = |key: &str| text.lines().find_map(|line| line.strip_prefix(key)).map(str::to_owned);
    if value(CONTENT_ID_KEY)? != content_id {
        return None;
    }
    let kinds = CacheKind::ALL.into_iter().filter(|kind| backup_file(&directory, *kind).is_file()).collect();
    Some(CoverBackup { created: value(TIME_KEY).unwrap_or_default(), directory, kinds })
}

fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(FILE_MODE).open(path)?;
    io::Write::write_all(&mut file, data)?;
    file.set_permissions(fs::Permissions::from_mode(FILE_MODE))?;
    file.sync_all()
}

/// 備份 Kobo 上現有的快取檔；中途失敗時刪掉做到一半的資料夾
pub fn create_backup(root: &Path, volume: &Path, image_id: &str, content_id: &str) -> io::Result<()> {
    let directory = backup_location(root, image_id);
    let partial = sidecar(&directory, PARTIAL_SUFFIX);
    fs::DirBuilder::new().recursive(true).mode(DIRECTORY_MODE).create(root)?;
    if partial.exists() {
        fs::remove_dir_all(&partial)?;
    }
    let created = ZonedDateTime::now().strftime(TIME_FORMAT).to_string();
    let result = (|| {
        fs::DirBuilder::new().mode(DIRECTORY_MODE).create(&partial)?;
        let book = format!("{CONTENT_ID_KEY}{content_id}\nImageId={image_id}\n{TIME_KEY}{created}\n");
        write_private(&partial.join(BOOK_FILE), book.as_bytes())?;
        for kind in CacheKind::ALL {
            let cache = cache_path(volume, image_id, kind);
            if cache.is_file() {
                write_private(&backup_file(&partial, kind), &fs::read(&cache)?)?;
            }
        }
        fs::rename(&partial, &directory)
    })();
    if result.is_err() {
        fs::remove_dir_all(&partial).unwrap_or_default();
    }
    result
}
