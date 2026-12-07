//! 書檔的備份與寫入：備份在 `backups/books/<識別的雜湊>/`（`paths`）（`book.txt` 記識別：Kobo 的 `ContentID` 或 Plato 書庫裡的路徑），
//! 檔案都是 0600，副檔名跟書檔相同（下面以 `.epub` 為例）：
//! - `original.epub`：最初的原書檔（第一次改寫前的內容），永遠保留、不參與輪替；「還原原書檔」一律回到它。
//!   Kobo 上的書被換成別的檔（例：Drive 重新下載）之後再改寫，那時的書檔變成新的原書檔，舊的轉成中間版本
//! - `book-<時間>.epub`：之後每次改寫前的內容（中間版本），只留最近 [`BOOK_BACKUPS_KEPT`] 份
//! - `former-original-<時間>.epub`：被取代的舊原書檔，跟原書檔一樣永遠保留
//! - 每份備份旁的 `.sha256` 記它自己的雜湊（還原前比對，備份損壞就拒絕）；`written.sha256` 記最近一次寫到 Kobo 的內容的雜湊，
//!   還原前用它確認 Kobo 上的書仍是我們寫的那份。`written.sha256` 在換檔前就寫好，換檔途中被強制結束時它已是新值、
//!   Kobo 上卻還是上一版，所以中間版本的雜湊（都是我們寫過的版本）也算「我們寫的」，不會把上一版誤當成新的原書檔
//!
//! 寫入比照設定檔（`device::conf::writing`）：中斷的暫存檔、預覽後被改過、電腦與 Kobo 的空間不夠 → 拒絕；
//! 備份後重讀比對雜湊；寫到書檔旁的暫存檔（`STAGING_SUFFIX`）、fsync、rename 取代，重讀比對雜湊。
//! 失敗時重讀 Kobo 上的書檔：跟寫入前相同就算沒動；不同就換回寫入前的內容，換回也失敗時保留備份並給手動步驟。

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use sha2::{Digest as _, Sha256};

use crate::device::database::backup::{BackupNaming, backup_key, backup_path, copy_private};
use crate::device::database::fault::FaultPoint;
use crate::device::database::{digest, remove_if_exists, replace_with, staging_path};
use crate::device::eject::EJECT_STEP;
use crate::device::layout::{disk_usage, sidecar};
use crate::device::report::format_size;
use crate::paths::backups_label;
use crate::problem::{Outcome, Problem};

pub const BOOKS_BACKUP_DIR: &str = "books";
/// 中間版本留幾份（最初的原書檔另外永遠保留）
pub const BOOK_BACKUPS_KEPT: usize = 3;
pub const EPUB_SUFFIX: &str = ".epub";
pub const PDF_SUFFIX: &str = ".pdf";
const BOOK_PREFIX: &str = "book-";
/// 被取代的舊原書檔：名稱不符合中間版本的命名，不參與輪替
const FORMER_PREFIX: &str = "former-original-";
const ORIGINAL_STEM: &str = "original";
const DIGEST_SUFFIX: &str = ".sha256";
const WRITTEN_FILE: &str = "written.sha256";
const BOOK_FILE: &str = "book.txt";
const CONTENT_ID_KEY: &str = "ContentID=";
/// 資料夾名稱用 `ContentID` 的 SHA-256 前 8 個位元組：路徑可能超過檔名長度上限
const NAME_BYTES: usize = 8;
const FILE_MODE: u32 = 0o600;
const DIRECTORY_MODE: u32 = 0o700;
/// 暫存檔之外再留的空間（FAT 的目錄項目等）
const SPACE_HEADROOM_BYTES: u64 = 1024 * 1024;
pub const UNCHANGED: &str = "Kobo 上的書檔沒有變更。";

pub type Digest = Vec<u8>;

pub fn content_digest(content: &[u8]) -> Digest {
    Sha256::digest(content).to_vec()
}

/// 小寫十六進位
const fn book_naming(suffix: &'static str) -> BackupNaming {
    BackupNaming { prefix: BOOK_PREFIX, suffix }
}

fn original_file(directory: &Path, suffix: &str) -> PathBuf {
    directory.join(format!("{ORIGINAL_STEM}{suffix}"))
}

pub fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(text, "{byte:02x}").unwrap_or_default();
    }
    text
}

/// `backups/books/<ContentID 的雜湊>/`
pub fn book_backup_directory(backup_root: &Path, content_id: &str) -> PathBuf {
    let name = hex(Sha256::digest(content_id.as_bytes()).get(..NAME_BYTES).unwrap_or_default());
    backup_root.join(BOOKS_BACKUP_DIR).join(name)
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|text| text.trim().to_owned())
}

/// 資料夾是這本書的（`book.txt` 的 `ContentID` 相同）
fn owned_by(directory: &Path, content_id: &str) -> bool {
    let owner = fs::read_to_string(directory.join(BOOK_FILE)).ok();
    owner.as_deref().and_then(|text| text.lines().find_map(|line| line.strip_prefix(CONTENT_ID_KEY)))
        == Some(content_id)
}

/// 最初的原書檔備份
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginalBackup {
    pub path: PathBuf,
    /// 備份時記下的雜湊（十六進位）
    digest: String,
    /// 這個工具寫過的版本的雜湊（十六進位）：最近一次寫的（`written.sha256`）與各中間版本
    written: BTreeSet<String>,
}

impl OriginalBackup {
    /// Kobo 上目前的書檔（雜湊）是這個工具寫過的版本，而且不是原書檔本身
    pub fn written_by_us(&self, current: &[u8]) -> bool {
        let current = hex(current);
        self.written.contains(&current) && current != self.digest
    }

    fn is_original(&self, current: &[u8]) -> bool {
        hex(current) == self.digest
    }
}

/// 這本書的原書檔備份（suffix 是書檔的副檔名，含「.」）；沒有或資料夾不是這本書的時是 None
pub fn original_backup(directory: &Path, content_id: &str, suffix: &'static str) -> Option<OriginalBackup> {
    let path = original_file(directory, suffix);
    if !owned_by(directory, content_id) || !path.is_file() {
        return None;
    }
    let intermediates = intermediate_backups(directory, suffix);
    let written = read_trimmed(&directory.join(WRITTEN_FILE))
        .into_iter()
        .chain(intermediates.iter().filter_map(|backup| read_trimmed(&sidecar(backup, DIGEST_SUFFIX))))
        .collect();
    Some(OriginalBackup { digest: read_trimmed(&sidecar(&path, DIGEST_SUFFIX))?, written, path })
}

/// 中間版本，新的在前
pub fn intermediate_backups(directory: &Path, suffix: &'static str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(directory) else { return Vec::new() };
    let mut found: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            Some((backup_key(path.file_name()?.to_str()?, book_naming(suffix))?, path))
        })
        .collect();
    found.sort_by(|left, right| right.0.cmp(&left.0));
    found.into_iter().map(|(_, path)| path).collect()
}

fn remove_with_digest(path: &Path) {
    remove_if_exists(path).unwrap_or_default();
    remove_if_exists(&sidecar(path, DIGEST_SUFFIX)).unwrap_or_default();
}

/// 中間版本只留最新的幾份；刪不掉的略過
fn rotate(directory: &Path, suffix: &'static str) {
    for path in intermediate_backups(directory, suffix).iter().skip(BOOK_BACKUPS_KEPT) {
        remove_with_digest(path);
    }
}

fn rename_with_digest(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)?;
    fs::rename(sidecar(from, DIGEST_SUFFIX), sidecar(to, DIGEST_SUFFIX))
}

fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(FILE_MODE).open(path)?;
    io::Write::write_all(&mut file, data)?;
    file.set_permissions(fs::Permissions::from_mode(FILE_MODE))?;
    file.sync_all()
}

fn size_of(content: &[u8]) -> u64 {
    u64::try_from(content.len()).unwrap_or(u64::MAX)
}

/// 上次寫入書檔被中斷（書檔旁留著暫存檔）時拒絕
pub fn check_interrupted(book: &Path) -> Outcome {
    let staging = staging_path(book);
    if !staging.exists() {
        return Ok(());
    }
    Err(Problem::Refused(format!(
        "上次寫入這本書的書檔時被中斷，處理之前不會改寫。\n暫存檔：{}\n\
         先確認書在 Kobo 上能正常開啟（不能開時用 cover restore --book-file 或 {} 裡的備份換回），\
         再刪掉暫存檔（rm '{}'）後重試。{UNCHANGED}",
        staging.display(),
        backups_label(BOOKS_BACKUP_DIR),
        staging.display()
    )))
}

fn check_free(directory: &Path, needed: u64, place: &str) -> Outcome {
    let needed = needed.saturating_add(SPACE_HEADROOM_BYTES);
    let available = disk_usage(directory)?.free;
    if available < needed {
        return Err(Problem::Refused(format!(
            "拒絕寫入：{place}剩餘空間不足（需要 {}，只剩 {}），請先清出空間。{UNCHANGED}",
            format_size(needed),
            format_size(available)
        )));
    }
    Ok(())
}

/// 一次對書檔的取代：before 是寫入前的雜湊（預覽時讀到的），content 是要寫的內容
#[derive(Debug, Clone, Copy)]
pub struct Replacement<'a> {
    pub book: &'a Path,
    pub before: &'a [u8],
    pub content: &'a [u8],
}

enum Failure {
    /// 書檔沒動
    Untouched(String),
    /// 已動到書檔
    Touched(String),
}

/// 寫入需要的外部條件；測試換掉備份位置、時間與故障注入
#[derive(Debug)]
pub struct BookWriter {
    /// 備份的根目錄（`backups`）
    pub backup_root: PathBuf,
    pub now: Timestamp,
    pub faults: Vec<FaultPoint>,
    /// 書檔的副檔名（含「.」），備份用同樣的副檔名
    pub suffix: &'static str,
}

fn current_digest(book: &Path) -> Result<Digest, String> {
    digest(book).map_err(|error| format!("讀取 {}：{error}", book.display()))
}

impl BookWriter {
    fn inject(&self, point: FaultPoint) -> Result<(), String> {
        if self.faults.contains(&point) { Err(format!("注入的故障：{}", point.name())) } else { Ok(()) }
    }

    /// 寫入前的共同檢查：中斷的暫存檔、預覽後被改過、Kobo 的空間
    fn preflight(change: Replacement<'_>) -> Outcome {
        check_interrupted(change.book)?;
        if current_digest(change.book).map_err(Problem::Fatal)? != change.before {
            return Err(Problem::Refused(format!(
                "拒絕寫入：預覽之後 Kobo 上的書檔被改過，為了不蓋掉那些變更而中止，請重新讀取後再試。{UNCHANGED}"
            )));
        }
        check_free(change.book.parent().unwrap_or_else(|| Path::new(".")), size_of(change.content), "Kobo ")
    }

    /// 備份目前的書檔、改寫。成功時回傳原書檔備份的位置
    pub fn write(&self, content_id: &str, change: Replacement<'_>) -> Outcome<PathBuf> {
        Self::preflight(change)?;
        let directory = self.prepare_directory(content_id, change)?;
        let original = original_backup(&directory, content_id, self.suffix);
        let at_original = original.as_ref().is_some_and(|original| original.is_original(change.before));
        let keeps_original =
            at_original || original.as_ref().is_some_and(|original| original.written_by_us(change.before));
        // fallback 是內容等於寫入前的備份：Kobo 上就是原書檔時直接用它，否則這次另外備份
        let (fallback, created) = match &original {
            Some(original) if at_original => {
                verify_backup(&original.path, &original.digest)?;
                (original.path.clone(), None)
            }
            _ => {
                let created = self.backup(&directory, change)?;
                (created.clone(), Some(created))
            }
        };
        let forget = || {
            if let Some(created) = &created {
                remove_with_digest(created);
            }
        };
        let written = directory.join(WRITTEN_FILE);
        let previous = fs::read(&written).ok();
        let revert_written = || match &previous {
            Some(bytes) => write_private(&written, bytes).unwrap_or_default(),
            None => remove_if_exists(&written).unwrap_or_default(),
        };
        if let Err(error) = write_private(&written, hex(&content_digest(change.content)).as_bytes()) {
            forget();
            return Err(Problem::Fatal(format!("記錄寫入的雜湊失敗：{error}。{UNCHANGED}")));
        }
        match self.replace(change) {
            Ok(()) => {
                if let Some(created) = created.as_ref().filter(|_| !keeps_original) {
                    self.promote(&directory, created).map_err(|error| {
                        Problem::Fatal(format!(
                            "書檔已改寫，但把備份整理成原書檔失敗：{error}（改寫前的書檔在 {}）",
                            created.display()
                        ))
                    })?;
                }
                rotate(&directory, self.suffix);
                Ok(original_file(&directory, self.suffix))
            }
            Err(Failure::Untouched(reason)) => {
                revert_written();
                forget();
                Err(Problem::Fatal(format!("改寫書檔失敗：{reason}。{UNCHANGED}")))
            }
            Err(Failure::Touched(reason)) => {
                revert_written();
                let problem = self.put_back(change, &fallback, &fallback, &format!("改寫書檔失敗：{reason}"));
                // 成功換回就跟「沒動到」一樣刪掉這次的備份：留著的話，它的雜湊會被當成「我們寫過的版本」；
                // 換回也失敗時保留（手動步驟要用）
                if matches!(problem, Problem::Restored(_)) {
                    forget();
                }
                Err(problem)
            }
        }
    }

    fn prepare_directory(&self, content_id: &str, change: Replacement<'_>) -> Outcome<PathBuf> {
        let failed = |error: io::Error| {
            Problem::Fatal(format!("備份書檔到 {} 失敗：{error}。{UNCHANGED}", backups_label(BOOKS_BACKUP_DIR)))
        };
        let directory = book_backup_directory(&self.backup_root, content_id);
        fs::DirBuilder::new().recursive(true).mode(DIRECTORY_MODE).create(&directory).map_err(failed)?;
        check_free(&directory, fs::metadata(change.book).map_err(failed)?.len(), "電腦")?;
        if !owned_by(&directory, content_id) {
            write_private(&directory.join(BOOK_FILE), format!("{CONTENT_ID_KEY}{content_id}\n").as_bytes())
                .map_err(failed)?;
        }
        Ok(directory)
    }

    /// 把 Kobo 上目前的書檔備份成中間版本（0600），重讀比對雜湊、記下雜湊
    fn backup(&self, directory: &Path, change: Replacement<'_>) -> Outcome<PathBuf> {
        let failed = |error: String| {
            Problem::Fatal(format!("備份書檔到 {} 失敗：{error}。{UNCHANGED}", backups_label(BOOKS_BACKUP_DIR)))
        };
        let backup = backup_path(directory, self.now, book_naming(self.suffix));
        copy_private(change.book, &backup).map_err(|error| failed(error.to_string()))?;
        if current_digest(&backup).map_err(failed)? != change.before {
            remove_if_exists(&backup).unwrap_or_default();
            return Err(Problem::Refused(format!("拒絕寫入：備份時 Kobo 上的書檔被改過。{UNCHANGED}")));
        }
        write_private(&sidecar(&backup, DIGEST_SUFFIX), hex(change.before).as_bytes()).map_err(|error| {
            remove_if_exists(&backup).unwrap_or_default();
            failed(error.to_string())
        })?;
        Ok(backup)
    }

    /// 這次的備份變成原書檔；原本的原書檔（Kobo 上的書被換過之前的）轉成中間版本
    fn promote(&self, directory: &Path, created: &Path) -> io::Result<()> {
        let original = original_file(directory, self.suffix);
        if original.is_file() {
            let former = BackupNaming { prefix: FORMER_PREFIX, suffix: self.suffix };
            rename_with_digest(&original, &backup_path(directory, self.now, former))?;
        }
        rename_with_digest(created, &original)
    }

    fn replace(&self, change: Replacement<'_>) -> Result<(), Failure> {
        let work = tempfile::tempdir().map_err(|error| Failure::Untouched(format!("建立暫存目錄：{error}")))?;
        let local = work.path().join(change.book.file_name().unwrap_or_default());
        fs::write(&local, change.content).map_err(|error| Failure::Untouched(format!("寫入本機暫存檔：{error}")))?;
        if let Err(reason) = replace_with(&local, change.book, || self.inject(FaultPoint::BeforeRename)) {
            // FAT 上 rename 覆蓋不是原子的：確認書檔還是寫入前的樣子，才算沒動
            let intact = current_digest(change.book).is_ok_and(|found| found == change.before);
            return Err(if intact { Failure::Untouched(reason) } else { Failure::Touched(reason) });
        }
        let verified = (|| -> Result<(), String> {
            self.inject(FaultPoint::AfterRename)?;
            self.inject(FaultPoint::Verify)?;
            if current_digest(change.book)? == content_digest(change.content) {
                Ok(())
            } else {
                Err("重讀後的內容跟寫入的不同".to_owned())
            }
        })();
        verified.map_err(Failure::Touched)
    }

    /// 已動到書檔才失敗：把 fallback（寫入前的內容）換回去，重讀比對。換回也失敗時，手動步驟用 manual（Mac 上的備份）
    fn put_back(&self, change: Replacement<'_>, fallback: &Path, manual: &Path, reason: &str) -> Problem {
        let result = (|| -> Result<(), String> {
            self.inject(FaultPoint::Restore)?;
            replace_with(fallback, change.book, || Ok(()))?;
            if current_digest(change.book)? == change.before {
                Ok(())
            } else {
                Err("換回後的內容跟寫入前不同".to_owned())
            }
        })();
        match result {
            Ok(()) => Problem::Restored(format!("{reason}。已把 Kobo 上的書檔換回寫入前的內容。")),
            Err(again) => {
                remove_if_exists(&staging_path(change.book)).unwrap_or_default();
                Problem::RestoreFailed(format!(
                    "{reason}。換回寫入前的內容也失敗：{again}。Kobo 上的書檔可能已損壞。\n\
                     請手動換回（照做前不要再執行任何寫入）：\n  1. cp '{}' '{}'\n  2. {EJECT_STEP}",
                    manual.display(),
                    change.book.display()
                ))
            }
        }
    }

    /// 把最初的原書檔換回 Kobo：備份的雜湊要跟備份時相同，Kobo 上的書必須是這個工具最近一次寫的那份。
    /// 失敗時換回還原前的內容，備份留著
    pub fn restore(&self, original: &OriginalBackup, book: &Path) -> Outcome {
        let content = verify_backup(&original.path, &original.digest)?;
        let before = current_digest(book).map_err(Problem::Fatal)?;
        if !original.written_by_us(&before) {
            return Err(Problem::Refused(format!(
                "拒絕還原：Kobo 上的書檔已經不是這個工具改寫的那份（可能被重新下載或換過），不蓋掉它。\n原書檔在 {}。{UNCHANGED}",
                original.path.display()
            )));
        }
        let change = Replacement { book, before: &before, content: &content };
        Self::preflight(change)?;
        let work =
            tempfile::tempdir().map_err(|error| Problem::Fatal(format!("建立暫存目錄：{error}。{UNCHANGED}")))?;
        let snapshot = work.path().join(book.file_name().unwrap_or_default());
        fs::copy(book, &snapshot)
            .map_err(|error| Problem::Fatal(format!("讀取 {}：{error}。{UNCHANGED}", book.display())))?;
        match self.replace(change) {
            Ok(()) => Ok(()),
            Err(Failure::Untouched(reason)) => Err(Problem::Fatal(format!("還原書檔失敗：{reason}。{UNCHANGED}"))),
            Err(Failure::Touched(reason)) => {
                Err(self.put_back(change, &snapshot, &original.path, &format!("還原書檔失敗：{reason}")))
            }
        }
    }
}

/// 讀備份並比對備份時記下的雜湊；損壞（讀不到、雜湊不同）就拒絕
fn verify_backup(path: &Path, expected: &str) -> Outcome<Vec<u8>> {
    let content =
        fs::read(path).map_err(|error| Problem::Fatal(format!("讀取備份 {}：{error}。{UNCHANGED}", path.display())))?;
    if hex(&content_digest(&content)) != expected {
        return Err(Problem::Refused(format!(
            "拒絕使用備份：{} 的雜湊跟備份時記下的不同（備份可能損壞）。{UNCHANGED}",
            path.display()
        )));
    }
    Ok(content)
}
