//! 裝置設定頁：改動先進草稿，「預覽並寫入…」用跟 CLI 的 `settings set` 相同的 `plan_conf`／`apply_conf`。
//! 警示級的設定（飛航模式）確認一次之後再問一次，第二次的按鈕是危險樣式。

use slint::{Model, VecModel};

use crate::device::conf::Conf;
use crate::device::conf::keys::KeyKind;
use crate::device::conf::writing::{ConfPlan, apply_conf, conf_backup_notice, conf_plan_lines};
use crate::device::database::EJECT_NOTICE;
use crate::gui::rows::conf::ConfState;
use crate::gui::shell::{Gui, Pending};
use crate::gui::ui::{ConfRow, DeviceConf, DialogKind};
use crate::gui::view::{count, model, shared};

const WARNING_TITLE: &str = "再確認一次：要改警示級的設定？";

pub const fn kind_index(kind: KeyKind) -> i32 {
    match kind {
        KeyKind::Toggle => 0,
        KeyKind::Number => 1,
        KeyKind::Text => 2,
    }
}

/// 把清單寫到畫面。`generation` 沒變而且列數相同時只改有變的列（`set_row_data`）：
/// 整個換掉模型會讓 Slint 重建每一列，正在打字的輸入框失焦，第二個字就打不進去
fn update_rows(globals: &DeviceConf<'_>, generation: i32, rows: Vec<ConfRow>) {
    let current = globals.get_rows();
    let existing = current.as_any().downcast_ref::<VecModel<ConfRow>>();
    match existing {
        Some(existing) if globals.get_generation() == generation && existing.row_count() == rows.len() => {
            for (index, row) in rows.into_iter().enumerate() {
                if existing.row_data(index).as_ref() != Some(&row) {
                    existing.set_row_data(index, row);
                }
            }
        }
        _ => {
            globals.set_rows(model(rows));
            globals.set_generation(generation);
        }
    }
}

pub fn refresh(state: &ConfState, globals: &DeviceConf<'_>) {
    let rows = state.rows();
    globals.set_has_problems(rows.iter().any(|row| !row.problem.is_empty()));
    update_rows(
        globals,
        state.generation,
        rows.into_iter()
            .map(|row| ConfRow {
                section: shared(&row.section),
                key: shared(row.key),
                label: shared(row.label),
                kind: kind_index(row.kind),
                value: shared(&row.value),
                editable: row.editable,
                reason: shared(&row.reason),
                tooltip: shared(&row.tooltip),
                changed: row.changed,
                warning: row.warning,
                problem: shared(&row.problem),
            })
            .collect(),
    );
    globals.set_status(shared(&state.status));
    let hidden = state.conf.as_ref().map_or(0, Conf::hidden_count);
    let hidden_text = if hidden == 0 {
        String::new()
    } else {
        format!("另有 {hidden} 個設定不在清單裡，不顯示（鍵名可能含個人資訊）。")
    };
    globals.set_hidden_text(shared(&hidden_text));
    globals.set_change_count(count(state.drafts.len()));
}

pub fn edit(gui: &Gui, key: &str, text: &str) {
    gui.state.borrow_mut().device_conf.edit(key, text);
    gui.refresh();
}

pub fn discard(gui: &Gui) {
    gui.state.borrow_mut().device_conf.discard();
    gui.refresh();
}

fn trimmed(lines: Vec<String>) -> Vec<String> {
    lines.into_iter().map(|line| line.trim().to_owned()).collect()
}

/// 「預覽並寫入…」：計畫有問題時列出原因，否則確認（有警示級的設定時，確認後再問一次）
pub fn write(gui: &Gui) {
    let plan = gui.state.borrow().device_conf.plan();
    match plan {
        Err(problems) => gui.show(DialogKind::Error, "設定沒有寫入", problems),
        Ok(plan) if plan.changes.is_empty() => {
            gui.show(DialogKind::Info, "沒有改動", trimmed(conf_plan_lines(&plan, false)));
        }
        Ok(plan) => {
            let lines = trimmed(conf_plan_lines(&plan, false));
            let pending =
                if plan.warnings().is_empty() { Pending::ConfWrite { plan } } else { Pending::ConfWarning { plan } };
            gui.confirm("確定寫入 Kobo 的設定？", lines, "寫入", false, pending);
        }
    }
}

/// 第一次確認之後：警示級的設定再問一次
pub fn confirm_warning(gui: &Gui, plan: ConfPlan) {
    let mut lines: Vec<String> = plan.warnings().iter().filter_map(|known| known.warning).map(str::to_owned).collect();
    lines.extend([String::new(), "確定還是要改？".to_owned()]);
    gui.confirm(WARNING_TITLE, lines, "確定要改", true, Pending::ConfWrite { plan });
}

pub fn apply(gui: &Gui, plan: &ConfPlan) {
    let result = apply_conf(plan);
    gui.reload();
    match result {
        Err(problem) => gui.show_error(problem.message()),
        Ok(backup) => {
            let mut lines = trimmed(conf_plan_lines(plan, true));
            lines.extend([conf_backup_notice(&backup), String::new(), EJECT_NOTICE.to_owned()]);
            gui.show(DialogKind::Info, "已寫入設定", lines);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;

    use i_slint_backend_testing::{ElementHandle, ElementQuery};
    use slint::platform::{PointerEventButton, WindowEvent};
    use slint::{ComponentHandle, LogicalSize, SharedString};

    use super::*;
    use crate::cli::Tab;
    use crate::gui::page_index;
    use crate::gui::ui::{AppState, AppWindow};

    fn first_number_field(window: &AppWindow) -> ElementHandle {
        ElementQuery::from_root(window)
            .match_descendants()
            .match_predicate(|element| element.accessible_placeholder_text().is_some_and(|text| text == "0～9999"))
            .find_first()
            .expect("找不到整數輸入框")
    }

    fn type_text(window: &AppWindow, text: &str) {
        let text = SharedString::from(text);
        window.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.window().dispatch_event(WindowEvent::KeyReleased { text });
    }

    /// 每打一個字都會 refresh；清單整個換掉時 Slint 重建每一列，輸入框失焦，第二個字就打不進去
    #[test]
    fn typing_two_digits_keeps_the_field_focused() {
        i_slint_backend_testing::init_no_event_loop();
        let window = AppWindow::new().expect("建立視窗");
        window.window().set_size(LogicalSize::new(1080.0, 760.0));
        let app = window.global::<AppState<'_>>();
        app.set_page(page_index(Tab::Settings));
        app.set_connected(true);
        let conf =
            Conf::parse(PathBuf::from("c"), b"[PowerOptions]\nAutoSleepMinutes=10\nAutoOffMinutes=45\n".to_vec());
        let state = Rc::new(RefCell::new(ConfState { conf: Some(conf), generation: 1, ..ConfState::default() }));
        let globals = window.global::<DeviceConf<'_>>();
        refresh(&state.borrow(), &globals);
        let weak = window.as_weak();
        let edited = Rc::clone(&state);
        globals.on_edited(move |key, text| {
            edited.borrow_mut().edit(&key, &text);
            if let Some(upgraded) = weak.upgrade() {
                refresh(&edited.borrow(), &upgraded.global::<DeviceConf<'_>>());
            }
        });

        let field = first_number_field(&window);
        field.set_accessible_value("");
        first_number_field(&window).mock_single_click(PointerEventButton::Left);
        type_text(&window, "2");
        type_text(&window, "5");
        assert_eq!(state.borrow().drafts.get("AutoSleepMinutes").map(String::as_str), Some("25"));
        assert_eq!(first_number_field(&window).accessible_value().as_deref(), Some("25"));

        // 放棄修改：清單重建，輸入框回到檔案裡的值
        state.borrow_mut().discard();
        refresh(&state.borrow(), &globals);
        assert_eq!(first_number_field(&window).accessible_value().as_deref(), Some("10"));
    }
}
