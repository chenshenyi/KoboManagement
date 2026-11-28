//! 把對照表存到電腦上（CLI 的 `--save-csv` 與視窗的「存對照表…」共用）：不能存到 Kobo、不覆寫既有檔（除非明確選擇）；
//! 寫入資料庫沒成功時刪掉，因為它描述的改動沒有發生。

use std::fs;
use std::path::Path;

use super::table::{TableEntry, table_text};
use crate::device::layout::on_device;
use crate::problem::{Outcome, Problem};

const TABLE_EXISTS: &str = "對照表已經存在，為了不蓋掉之前的對照表而拒絕；請換一個檔名，或加上 --overwrite-csv 覆寫";

/// 對照表的位置：不能在 Kobo 上；已存在時要明確 `overwrite` 才覆寫
pub fn check_table_target(volume: &Path, path: &Path, overwrite: bool) -> Outcome {
    if on_device(volume, path)? {
        return Err(Problem::Usage(format!("對照表要存在電腦上，不能存到 Kobo：{}", path.display())));
    }
    if path.exists() && !overwrite {
        return Err(Problem::Usage(format!("{TABLE_EXISTS}：{}", path.display())));
    }
    Ok(())
}

/// 寫出對照表（不檢查位置；先呼叫 [`check_table_target`]）
pub fn write_table(path: &Path, entries: &[TableEntry]) -> Outcome {
    fs::write(path, table_text(entries))
        .map_err(|error| Problem::Fatal(format!("寫入對照表 {} 失敗：{error}", path.display())))
}

/// 檢查位置後寫出對照表
pub fn save_table(volume: &Path, path: &Path, entries: &[TableEntry], overwrite: bool) -> Outcome {
    check_table_target(volume, path, overwrite)?;
    write_table(path, entries)
}

/// 寫入沒成功時，對照表描述的是沒發生的改動：刪掉並在訊息裡說明。
/// 還原也失敗（結束碼 5）時 Kobo 上的狀態不確定，留著對照表給手動復原參考
pub fn discard_table(problem: Problem, path: &Path) -> Problem {
    if matches!(problem, Problem::RestoreFailed(_)) {
        return problem.with_note(&format!("對照表留在 {}，內容是這次要做的改動，可對照手動復原。", path.display()));
    }
    let note = match fs::remove_file(path) {
        Ok(()) => format!("標題沒有改，已刪掉這次存的對照表 {}。", path.display()),
        Err(error) => {
            format!("標題沒有改；對照表 {} 描述的是沒發生的改動，刪除失敗（{error}），請自行刪掉。", path.display())
        }
    };
    problem.with_note(&note)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> TableEntry {
        TableEntry {
            content_id: "file:///mnt/onboard/a.epub".to_owned(),
            old_title: "A".to_owned(),
            new_title: "01 A".to_owned(),
        }
    }

    #[test]
    fn save_refuses_existing_file_unless_overwrite() {
        let volume = tempfile::tempdir().expect("volume");
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("對照表.csv");
        save_table(volume.path(), &path, &[entry()], false).expect("first save");
        let refused = save_table(volume.path(), &path, &[], false).expect_err("existing file");
        assert!(refused.message().contains(TABLE_EXISTS), "{}", refused.message());
        save_table(volume.path(), &path, &[], true).expect("overwrite");
        assert_eq!(fs::read_to_string(&path).expect("read"), table_text(&[]));
    }

    #[test]
    fn save_refuses_device() {
        let volume = tempfile::tempdir().expect("volume");
        let refused = save_table(volume.path(), &volume.path().join("x.csv"), &[entry()], true).expect_err("on device");
        assert!(refused.message().contains("不能存到 Kobo"), "{}", refused.message());
    }
}
