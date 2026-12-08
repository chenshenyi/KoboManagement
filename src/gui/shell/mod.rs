//! 視窗的狀態與共用動作：重新讀取書庫、對話框、背景工作。各頁的事件在 `pages/`。

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fmt;
use std::mem;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use slint::ComponentHandle;

mod dialog;

#[cfg(test)]
pub use dialog::DETAILS_COLLAPSE_OVER;
pub use dialog::{Details, Dialog, Pending};

use super::batch_rename::BatchSession;
use super::batch_rename::view::refresh as refresh_batch;
use super::cover::CoverSession;
use super::cover::view::refresh as refresh_cover;
use super::notes::NotesSession;
use super::notes::view::refresh_notes;
use super::pages::device_conf::refresh as refresh_conf;
use super::pages::import_meta::{ImportDraft, refresh as refresh_import_info};
use super::pages::library::prune_hidden_selection;
use super::pages::managed::ScreensaverSession;
use super::pages::plato::PlatoSession;
use super::pages::tidy::PendingImports;
use super::rows::changes::ChangePreview;
use super::rows::conf::ConfState;
use super::rows::library::ShelfView;
use super::settings::{
    Loaded, Section, SidebarSettings, load_settings, reset_settings, save_section, settings_path, sidebar_value,
};
use super::sidebar::Draft;
use super::sidebar::meta::Metadata;
use super::survey::{Survey, changes_since_last_connection};
use super::table::TableState;
use super::table::details::file_sizes;
use super::table::filters::drop_complete_choices;
use super::table::settings::layout_value;
use super::table::table_books;
use super::ui::{
    AppState, AppWindow, BatchRename, DeviceConf, DialogKind, ImportInfo, Notes, PlatoLibrary, ResultKind,
    SidebarCover, SidebarMeta,
};
use super::view::{refresh_all, refresh_plato};
use crate::device::library::{Library, open_library};
use crate::device::snapshot::{snapshot_warning, take_snapshot};
use crate::edits::metadata::info::read_records;
use crate::problem::EXIT_REFUSED;

const NOT_CONNECTED_TITLE: &str = "Kobo 沒有連線";
const NOT_CONNECTED_HINT: &str = "接上 Kobo 後按「重新讀取」。";
const BLOCKED_TITLE: &str = "需要先處理";
const BLOCKED_HINT: &str = "照上面的步驟處理後按「重新讀取」。";
const SAVE_DISCARD_TEXT: &str = "放棄修改";
const SETTINGS_PROBLEM_HINT: &str = "這次先用預設值（欄位、側欄分頁的改動只留到關閉視窗），不會再提示。\
                                     按「恢復預設」會把現在的檔案改名成 ui.json.broken 留著，重新建立設定檔。";

/// 頁面下方的結果區塊（預覽、完成、失敗）
#[derive(Debug)]
pub struct ResultPanel {
    pub kind: ResultKind,
    pub title: String,
    pub lines: Vec<String>,
}

#[derive(Debug)]
pub struct State {
    pub volume: PathBuf,
    pub library: Option<(PathBuf, Library)>,
    /// 側欄用的書籍資料（跟 library 一起讀；讀不到書庫時是空的）
    pub metadata: Metadata,
    /// 總覽與整理頁的掃描結果（跟 library 一起讀）
    pub survey: Option<Survey>,
    /// 讀不到書庫時的原因
    pub status: String,
    /// 讀不到是因為要先處理（例：上次寫入中斷），不是沒接上
    pub blocked: bool,
    pub files: Vec<PathBuf>,
    /// 匯入頁右邊選取的書與各本的書籍資料、txt 封面
    pub import_draft: ImportDraft,
    /// 書庫頁的篩選與搜尋（搜尋框的字在使用者決定儲存或放棄前不算數）
    pub view: ShelfView,
    pub search: String,
    /// 書庫頁選的書（跨篩選保留），側欄編輯的對象
    pub selected: BTreeSet<String>,
    pub draft: Draft,
    pub sidebar_settings: SidebarSettings,
    /// 表格的欄位設定、篩選字、雙擊交給側欄的書
    pub table: TableState,
    /// 視窗設定檔（ui.json）；找不到家目錄時是 None，設定只留在記憶體裡
    pub settings_path: Option<PathBuf>,
    /// 設定檔讀不懂或存不進去的原因；同一次執行只提示一次
    pub settings_problem: Option<String>,
    pub settings_problem_reported: bool,
    /// 多選側欄「批次改標題」分頁的順序與剛套用的計畫
    pub batch: BatchSession,
    /// 單選側欄「檔案」分頁的書封：選好還沒套用的圖片、目前封面的圖
    pub cover: CoverSession,
    /// 螢幕保護程式圖片的選取與縮圖
    pub screensaver: ScreensaverSession,
    /// 裝置設定頁的設定檔與草稿
    pub device_conf: ConfState,
    /// 筆記頁的書籤、標註、生字本與篩選（跟 library 一起讀）
    pub notes: NotesSession,
    /// Plato 書庫頁的書與勾選（跟 library 一起讀）
    pub plato: PlatoSession,
    pub import_result: Option<ResultPanel>,
    /// 匯入時暫存、等著歸櫃時寫進資料庫的書籍資料（整理頁列出，跟書庫一起重讀）
    pub pending_imports: PendingImports,
    pub dialog: Dialog,
    pub pending: Option<Pending>,
    pub busy: Option<String>,
}

impl State {
    pub fn new(volume: PathBuf) -> Self {
        Self {
            volume,
            library: None,
            metadata: Metadata::default(),
            survey: None,
            status: String::new(),
            blocked: false,
            files: Vec::new(),
            import_draft: ImportDraft::default(),
            view: ShelfView::All,
            search: String::new(),
            selected: BTreeSet::new(),
            draft: Draft::default(),
            sidebar_settings: SidebarSettings::default(),
            table: TableState::default(),
            settings_path: None,
            settings_problem: None,
            settings_problem_reported: false,
            batch: BatchSession::default(),
            cover: CoverSession::default(),
            screensaver: ScreensaverSession::default(),
            device_conf: ConfState::default(),
            notes: NotesSession::default(),
            plato: PlatoSession::default(),
            import_result: None,
            pending_imports: PendingImports::default(),
            dialog: Dialog::default(),
            pending: None,
            busy: None,
        }
    }
}

/// 背景工作完成後要在 UI 執行緒上做的事
type Finished = Box<dyn FnOnce(&Rc<Gui>) + Send>;

/// 視窗跟著程式活到結束，所以直接持有 `AppWindow`；背景執行緒拿的是 `as_weak()`
pub struct Gui {
    app: AppWindow,
    pub state: RefCell<State>,
    finished: Arc<Mutex<Vec<Finished>>>,
}

impl fmt::Debug for Gui {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Gui").field("state", &self.state).finish_non_exhaustive()
    }
}

impl Gui {
    pub fn new(app: AppWindow, volume: PathBuf) -> Self {
        Self { app, state: RefCell::new(State::new(volume)), finished: Arc::new(Mutex::new(Vec::new())) }
    }

    pub fn globals(&self) -> AppState<'_> {
        self.app.global::<AppState<'_>>()
    }

    pub const fn window(&self) -> &AppWindow {
        &self.app
    }

    pub fn reload(&self) {
        {
            let mut state = self.state.borrow_mut();
            // 跟子命令一樣，讀取前存裝置快照；存不了只在總覽「跟上次比較」警告
            let snapshot_problem = take_snapshot(&state.volume).err().map(|reason| snapshot_warning(&reason));
            let opened = open_library(&state.volume).and_then(|loaded| {
                let (records, series_ids) = read_records(&loaded.0)?;
                Ok((loaded, Metadata::new(records, series_ids)))
            });
            match opened {
                Ok((loaded, mut metadata)) => {
                    metadata.file_sizes = file_sizes(&state.volume, &loaded.1);
                    drop_complete_choices(&mut state.table.filters, &table_books(&loaded.1, &metadata));
                    let changes = changes_since_last_connection(snapshot_problem, &state.volume, &loaded.1);
                    state.survey = Some(Survey::scan(&state.volume, &loaded.1, changes));
                    state.library = Some(loaded);
                    state.metadata = metadata;
                    state.status.clear();
                    state.blocked = false;
                }
                Err(problem) => {
                    state.library = None;
                    state.metadata = Metadata::default();
                    state.survey = None;
                    problem.message().clone_into(&mut state.status);
                    state.blocked = problem.exit_code() == EXIT_REFUSED;
                }
            }
            let volume = state.volume.clone();
            state.device_conf.load(&volume);
            state.plato.load(&volume);
            let pending = PendingImports::load(&volume, state.library.as_ref().map(|(_, library)| library));
            state.pending_imports = pending;
        }
        // 筆記頁的資料跟書庫一起重讀（讀不到書庫時清空）
        let mut guard = self.state.borrow_mut();
        let state = &mut *guard;
        state.notes.load(&state.volume, state.library.as_ref().map(|(_, library)| library));
        drop(guard);
        // 草稿是對著讀取前的書庫做的，重新讀取後作廢（有修改時會先問過，見 pages/library/leave.rs）；
        // 書不見或 Kobo 斷線時，選取不能留到重新接上
        self.state.borrow_mut().draft = Draft::default();
        // 書封區塊的狀態是對著讀取前的 Kobo 讀的
        self.state.borrow().cover.shown.forget();
        prune_hidden_selection(self);
        self.refresh();
    }

    pub fn refresh(&self) {
        let state = self.state.borrow();
        refresh_all(&state, &self.globals(), &self.app.global::<SidebarMeta<'_>>());
        refresh_batch(&state, &self.app.global::<BatchRename<'_>>());
        refresh_cover(&state, &state.cover, &self.app.global::<SidebarCover<'_>>());
        refresh_conf(&state.device_conf, &self.app.global::<DeviceConf<'_>>());
        refresh_notes(&state, &self.app.global::<Notes<'_>>());
        refresh_plato(&state.plato, &self.app.global::<PlatoLibrary<'_>>());
        refresh_import_info(&state.import_draft, &self.app.global::<ImportInfo<'_>>());
    }

    /// 讀本機的視窗設定（開視窗時一次）；讀不懂時用預設值，之後提示一次
    pub fn load_settings(&self) {
        let path = settings_path();
        let loaded = path.as_deref().map_or_else(Loaded::default, load_settings);
        let mut state = self.state.borrow_mut();
        state.sidebar_settings = loaded.sidebar;
        state.table.layout = loaded.table;
        state.settings_problem = loaded.problem;
        state.settings_path = path;
    }

    /// 存一個區段到 ui.json；存不進去時提示一次（可恢復預設），設定留在記憶體裡照常使用
    pub fn save_settings(&self, section: Section) {
        let state = self.state.borrow();
        let Some(path) = state.settings_path.clone() else { return };
        let value = match section {
            Section::Sidebar => sidebar_value(&state.sidebar_settings),
            Section::Table => layout_value(&state.table.layout),
        };
        drop(state);
        if let Err(reason) = save_section(&path, section, value) {
            self.state.borrow_mut().settings_problem = Some(reason);
            self.report_settings_problem();
        }
    }

    /// 設定檔有問題時的提示（同一次執行只一次）：「恢復預設」或維持現狀
    pub fn report_settings_problem(&self) {
        let mut state = self.state.borrow_mut();
        let Some(reason) = state.settings_problem.clone() else { return };
        if state.settings_problem_reported || state.dialog.visible {
            return;
        }
        state.settings_problem_reported = true;
        drop(state);
        let lines = vec![reason, String::new(), SETTINGS_PROBLEM_HINT.to_owned()];
        self.confirm("視窗設定檔有問題", lines, "恢復預設", false, Pending::ResetSettings);
    }

    /// 「恢復預設」：舊檔改名留著，寫一份預設設定，畫面也回到預設
    pub fn reset_settings(&self) {
        let Some(path) = self.state.borrow().settings_path.clone() else { return };
        if let Err(reason) = reset_settings(&path) {
            return self.show_error(&reason);
        }
        let mut state = self.state.borrow_mut();
        state.sidebar_settings = SidebarSettings::default();
        state.table.layout = Loaded::default().table;
        state.settings_problem = None;
        drop(state);
        self.refresh();
    }

    pub fn show(&self, kind: DialogKind, title: &str, lines: Vec<String>) {
        self.state.borrow_mut().dialog = Dialog {
            visible: true,
            kind: Some(kind),
            title: title.to_owned(),
            lines,
            confirm_text: String::new(),
            discard_text: String::new(),
            cancel_text: String::new(),
            destructive: false,
            details: None,
            preview: None,
        };
        self.refresh();
    }

    /// 已經完成、再提供一個後續動作（例：套用後「存對照表…」／「關閉」）
    pub fn confirm_or_close(
        &self,
        title: &str,
        lines: Vec<String>,
        confirm_text: &str,
        close_text: &str,
        pending: Pending,
    ) {
        self.confirm(title, lines, confirm_text, false, pending);
        close_text.clone_into(&mut self.state.borrow_mut().dialog.cancel_text);
        self.refresh();
    }

    /// 有未儲存的修改時的「儲存／放棄修改／取消」
    pub fn ask_save(&self, title: &str, lines: Vec<String>, pending: Pending) {
        self.confirm(title, lines, "儲存", false, pending);
        SAVE_DISCARD_TEXT.clone_into(&mut self.state.borrow_mut().dialog.discard_text);
        self.refresh();
    }

    /// 第一行當標題，其餘當內容
    pub fn show_error(&self, message: &str) {
        let mut lines = message.lines().map(str::to_owned);
        let title = lines.next().unwrap_or_default();
        self.show(DialogKind::Error, &title, lines.collect());
    }

    pub fn confirm(&self, title: &str, lines: Vec<String>, confirm_text: &str, destructive: bool, pending: Pending) {
        self.confirm_with_details(title, lines, None, confirm_text, destructive, pending);
    }

    pub fn confirm_with_details(
        &self,
        title: &str,
        lines: Vec<String>,
        details: Option<Details>,
        confirm_text: &str,
        destructive: bool,
        pending: Pending,
    ) {
        let mut state = self.state.borrow_mut();
        state.pending = Some(pending);
        state.dialog = Dialog {
            visible: true,
            kind: Some(DialogKind::Confirm),
            title: title.to_owned(),
            lines,
            confirm_text: confirm_text.to_owned(),
            discard_text: String::new(),
            cancel_text: String::new(),
            destructive,
            details,
            preview: None,
        };
        drop(state);
        self.refresh();
    }

    /// 確認前先看「舊值 → 新值」預覽（書庫側欄的儲存）
    pub fn confirm_with_preview(
        &self,
        title: &str,
        preview: ChangePreview,
        lines: Vec<String>,
        destructive: bool,
        pending: Pending,
    ) {
        self.confirm(title, lines, "儲存", destructive, pending);
        self.state.borrow_mut().dialog.preview = Some(preview);
        self.refresh();
    }

    /// 展開或收合對話框裡的清單
    pub fn toggle_details(&self) {
        if let Some(details) = self.state.borrow_mut().dialog.details.as_mut() {
            details.expanded = !details.expanded;
        }
        self.refresh();
    }

    pub fn close_dialog(&self) {
        let mut state = self.state.borrow_mut();
        state.dialog.visible = false;
        state.pending = None;
        drop(state);
        self.refresh();
    }

    /// 按下確認：關掉對話框並取出待執行的動作
    pub fn take_pending(&self) -> Option<Pending> {
        let pending = {
            let mut state = self.state.borrow_mut();
            state.dialog.visible = false;
            state.pending.take()
        };
        self.refresh();
        pending
    }

    /// 書庫讀不到時跳出提示並回傳 None
    pub fn require_library(&self) -> Option<(PathBuf, Library)> {
        let state = self.state.borrow();
        if let Some(loaded) = &state.library {
            return Some(loaded.clone());
        }
        let status = state.status.clone();
        let (title, hint) =
            if state.blocked { (BLOCKED_TITLE, BLOCKED_HINT) } else { (NOT_CONNECTED_TITLE, NOT_CONNECTED_HINT) };
        drop(state);
        self.show(DialogKind::Error, title, vec![status, String::new(), hint.to_owned()]);
        None
    }

    /// 在背景執行緒跑 work，完成後回到 UI 執行緒執行 then；期間顯示 `busy_text`
    pub fn spawn<R: Send + 'static>(
        self: &Rc<Self>,
        busy_text: &str,
        work: impl FnOnce() -> R + Send + 'static,
        then: impl FnOnce(&Rc<Self>, R) + Send + 'static,
    ) {
        self.state.borrow_mut().busy = Some(busy_text.to_owned());
        self.refresh();
        let finished = Arc::clone(&self.finished);
        let app = self.app.as_weak();
        thread::spawn(move || {
            let result = work();
            finished
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(Box::new(move |gui: &Rc<Self>| then(gui, result)));
            // 視窗已關閉時沒有事件迴圈可回，結果就不需要了
            app.upgrade_in_event_loop(|app| app.global::<AppState<'_>>().invoke_background_finished())
                .unwrap_or_default();
        });
    }

    pub fn background_finished(self: &Rc<Self>) {
        self.state.borrow_mut().busy = None;
        let tasks: Vec<Finished> = mem::take(&mut *self.finished.lock().unwrap_or_else(PoisonError::into_inner));
        for task in tasks {
            task(self);
        }
        self.refresh();
    }
}
