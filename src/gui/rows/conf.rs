//! 「裝置設定」頁的狀態與資料列（純函式）：讀到的設定檔、還沒寫入的改動（草稿），以及畫面上每個設定的一列。

use std::collections::BTreeMap;
use std::path::Path;

use crate::device::conf::keys::KeyKind;
use crate::device::conf::writing::{ConfPlan, plan_conf};
use crate::device::conf::{Conf, Setting, Value, read_conf};

/// 讀到的設定檔與草稿（鍵 → 輸入的文字）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfState {
    pub conf: Option<Conf>,
    /// 讀不到時的原因
    pub status: String,
    pub drafts: BTreeMap<&'static str, String>,
    /// 重新讀取或放棄修改時加一：畫面要整個重建清單（輸入框、開關回到檔案裡的值）；
    /// 只是改了一個值時不變，畫面就地更新那一列，正在打字的輸入框不會失焦
    pub generation: i32,
}

/// 畫面上的一個設定
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfRowData {
    /// 這個區段的第一列才有（區段標題）
    pub section: String,
    pub key: &'static str,
    pub label: &'static str,
    pub kind: KeyKind,
    /// 輸入框或開關顯示的值（草稿或檔案裡的值）
    pub value: String,
    pub editable: bool,
    /// 不能改的原因
    pub reason: String,
    pub tooltip: String,
    /// 跟檔案裡的值不同（還沒寫入）
    pub changed: bool,
    pub warning: bool,
    /// 草稿的值不對時的原因
    pub problem: String,
}

impl ConfState {
    /// 重新讀取；檔案內容沒變時保留草稿（例：寫入失敗或只是重新整理），變了就作廢
    pub fn load(&mut self, volume: &Path) {
        let generation = self.generation.wrapping_add(1);
        match read_conf(volume) {
            Ok(conf) => {
                if self.conf.as_ref().is_none_or(|old| old.bytes != conf.bytes) {
                    self.drafts.clear();
                }
                self.conf = Some(conf);
                self.status.clear();
            }
            Err(problem) => {
                *self = Self { status: problem.message().to_owned(), ..Self::default() };
            }
        }
        self.generation = generation;
    }

    /// 「放棄修改」：拿掉所有草稿，畫面重建清單
    pub fn discard(&mut self) {
        self.drafts.clear();
        self.generation = self.generation.wrapping_add(1);
    }

    /// 輸入框或開關改了：跟檔案裡的值相同就拿掉草稿
    pub fn edit(&mut self, key: &str, text: &str) {
        let Some(setting) = self.settings().into_iter().find(|setting| setting.known.key == key) else { return };
        let same = setting.current.is_ok_and(|current| Value::parse(setting.known.kind, text.trim()) == Ok(current));
        if same {
            self.drafts.remove(setting.known.key);
        } else {
            self.drafts.insert(setting.known.key, text.to_owned());
        }
    }

    fn settings(&self) -> Vec<Setting> {
        self.conf.as_ref().map_or_default(Conf::settings)
    }

    pub fn rows(&self) -> Vec<ConfRowData> {
        let mut previous = None;
        self.settings()
            .into_iter()
            .map(|setting| {
                let known = setting.known;
                let draft = self.drafts.get(known.key);
                let section = known.section;
                let heading = if previous == Some(section) {
                    String::new()
                } else {
                    format!("{}（[{}]）", section.label(), section.name())
                };
                previous = Some(section);
                let current_text =
                    setting.current.as_ref().map_or_else(|_| setting.shown.clone(), |value| value.text());
                let problem = draft.and_then(|text| Value::parse(known.kind, text.trim()).err()).unwrap_or_default();
                ConfRowData {
                    section: heading,
                    key: known.key,
                    label: known.label,
                    kind: known.kind,
                    value: draft.cloned().unwrap_or(current_text),
                    editable: setting.current.is_ok(),
                    reason: setting.current.err().unwrap_or_default(),
                    tooltip: known.tooltip(),
                    changed: draft.is_some(),
                    warning: known.warning.is_some(),
                    problem,
                }
            })
            .collect()
    }

    /// 草稿換成計畫（跟 CLI 的 `settings set` 相同）；有問題時是原因
    pub fn plan(&self) -> Result<ConfPlan, Vec<String>> {
        let Some(conf) = &self.conf else { return Err(vec![self.status.clone()]) };
        let requests: Vec<(String, String)> =
            self.drafts.iter().map(|(key, text)| ((*key).to_owned(), text.clone())).collect();
        plan_conf(conf, &requests)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;

    fn state() -> ConfState {
        let text = "[PowerOptions]\nAutoSleepMinutes=10\nShowBookCover=true\n[ApplicationPreferences]\nAIRPLANE_MODE=true\n\
                    [Reading]\nreadingLineHeight=1.2\nprivateKey=x\n";
        let conf = Conf::parse(PathBuf::from("c"), text.as_bytes().to_vec());
        ConfState { conf: Some(conf), ..ConfState::default() }
    }

    #[test]
    fn rows_group_by_section_and_mark_drafts() {
        let mut state = state();
        state.edit("AutoSleepMinutes", "5");
        state.edit("ShowBookCover", "true");
        let rows = state.rows();
        let summary: Vec<(&str, &str, bool, bool)> =
            rows.iter().map(|row| (row.section.as_str(), row.value.as_str(), row.changed, row.editable)).collect();
        assert_eq!(
            summary,
            [
                ("閱讀（[Reading]）", "1.2", false, false),
                ("電源與休眠（[PowerOptions]）", "5", true, true),
                ("", "true", false, true),
                ("連線（[ApplicationPreferences]）", "true", false, true),
            ]
        );
        assert!(rows[3].warning);
        assert_eq!(rows[0].reason, "這一版只顯示、不能改");
    }

    /// 上次寫入中斷時，頁面拿到完整的處理步驟（不只第一行），草稿與設定都清掉
    #[test]
    fn interrupted_write_keeps_every_step() {
        let volume = tempfile::tempdir().unwrap();
        let kobo = volume.path().join(".kobo");
        fs::create_dir_all(kobo.join("Kobo")).unwrap();
        fs::write(kobo.join("KoboReader.sqlite"), b"").unwrap();
        fs::write(kobo.join("Kobo/Kobo eReader.conf"), b"[PowerOptions]\nAutoSleepMinutes=10\n").unwrap();
        let mut state = state();
        state.edit("AutoSleepMinutes", "5");
        fs::write(kobo.join("Kobo/Kobo eReader.conf.kobo-writing"), b"").unwrap();
        state.load(volume.path());
        assert!(state.conf.is_none() && state.drafts.is_empty());
        let lines: Vec<&str> = state.status.lines().collect();
        assert!(lines.len() >= 4, "{lines:?}");
        assert!(lines[0].contains("上次寫入 Kobo 的設定檔時被中斷"), "{lines:?}");
        assert!(lines.last().is_some_and(|line| line.contains("rm '")), "{lines:?}");
    }

    #[test]
    fn setting_back_to_the_file_value_drops_the_draft() {
        let mut state = state();
        state.edit("AutoSleepMinutes", "5");
        state.edit("AutoSleepMinutes", " 10 ");
        assert!(state.drafts.is_empty());
        let before = state.generation;
        state.edit("AutoSleepMinutes", "abc");
        assert_eq!(state.generation, before, "改值不重建清單");
        assert_eq!(state.rows()[1].problem, "要是 0～9999 的整數，不是「abc」");
        assert!(state.plan().is_err());
        state.edit("AutoSleepMinutes", "20");
        state.edit("AIRPLANE_MODE", "false");
        let plan = state.plan().unwrap();
        assert_eq!(plan.changes.len(), 2);
        assert_eq!(plan.warnings().len(), 1);
    }
}
