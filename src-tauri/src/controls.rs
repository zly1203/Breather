use crate::diagnostics::{DiagnosticEvent, Diagnostics};
use crate::server;
use crate::state::{SaveStatus, StateManager};
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::{DialogExt, FilePath};

// Open only this fixed page. No issue parameters or diagnostics cross this boundary.
#[tauri::command]
pub async fn open_feedback_page() -> bool {
    #[cfg(target_os = "macos")]
    {
        tauri::async_runtime::spawn_blocking(|| {
            std::process::Command::new("/usr/bin/open")
                .arg("https://github.com/zly1203/Breather/issues/new")
                .status()
                .is_ok_and(|s| s.success())
        })
        .await
        .unwrap_or(false)
    }
    #[cfg(not(target_os = "macos"))]
    false
}

const PERSISTENCE_UNAVAILABLE: &str =
    "History saving is unavailable. Restart Breather after repairing its local data file.";
const WRITE_PENDING: &str =
    "Breather could not save this change. Your previous setting is still active.";
const SAVE_DIALOG_UNAVAILABLE: &str = "The save window could not be opened.";
const NOTIFICATION_TEST_FAILED: &str =
    "Couldn’t send a test. Check System Settings → Notifications → Breather.";

fn local_destination(selected: Option<FilePath>) -> Result<Option<String>, String> {
    selected
        .map(|path| {
            path.into_path()
                .map_err(|_| SAVE_DIALOG_UNAVAILABLE.to_owned())
                .and_then(|path| {
                    path.into_os_string()
                        .into_string()
                        .map_err(|_| SAVE_DIALOG_UNAVAILABLE.to_owned())
                })
        })
        .transpose()
}

#[tauri::command]
pub async fn choose_diagnostics_destination(
    app_handle: AppHandle,
) -> Result<Option<String>, String> {
    let selected = app_handle
        .dialog()
        .file()
        .set_file_name("breather-diagnostics.json")
        .add_filter("JSON", &["json"])
        .blocking_save_file();

    local_destination(selected)
}

#[tauri::command]
pub fn get_launch_at_login(app_handle: AppHandle) -> Result<bool, String> {
    app_handle
        .autolaunch()
        .is_enabled()
        .map_err(|_| "Launch at login status is unavailable.".to_owned())
}

#[tauri::command]
pub fn set_launch_at_login(app_handle: AppHandle, enabled: bool) -> Result<(), String> {
    let manager = app_handle.autolaunch();
    let result = if enabled {
        manager.enable()
    } else {
        manager.disable()
    };
    result.map_err(|_| "Launch at login could not be updated.".to_owned())
}

#[tauri::command]
pub async fn test_notification(
    app_handle: AppHandle,
    diagnostics: tauri::State<'_, Arc<Diagnostics>>,
) -> Result<(), String> {
    let submitted = tokio::task::spawn_blocking(move || {
        server::send_notification_now(
            &app_handle,
            "Breather notifications are ready",
            "This is a test. Breather will use notifications for gentle break reminders.",
        )
    })
    .await
    .unwrap_or(false);
    notification_test_result(submitted, &diagnostics)
}

fn notification_test_result(submitted: bool, diagnostics: &Diagnostics) -> Result<(), String> {
    if submitted {
        return Ok(());
    }
    diagnostics.record(DiagnosticEvent::NotificationTestFailed);
    Err(NOTIFICATION_TEST_FAILED.to_owned())
}

#[tauri::command]
pub fn clear_activity(
    app_handle: AppHandle,
    state_mgr: tauri::State<'_, Arc<StateManager>>,
    diagnostics: tauri::State<'_, Arc<Diagnostics>>,
) -> Result<(), String> {
    match state_mgr.clear_activity_and_save() {
        Ok(SaveStatus::Saved | SaveStatus::Unchanged) => {
            diagnostics.record(DiagnosticEvent::ActivityCleared);
            app_handle.emit("session-updated", ()).ok();
            Ok(())
        }
        Ok(SaveStatus::Disabled) => Err(PERSISTENCE_UNAVAILABLE.to_owned()),
        Err(error) => {
            if error.should_notify_user() {
                server::send_notification(
                    &app_handle,
                    "Breather couldn't clear your history",
                    "Your existing history was kept because the change could not be saved safely.",
                );
            }
            Err(WRITE_PENDING.to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_errors_do_not_expose_paths_or_raw_system_errors() {
        for message in [
            PERSISTENCE_UNAVAILABLE,
            WRITE_PENDING,
            SAVE_DIALOG_UNAVAILABLE,
            NOTIFICATION_TEST_FAILED,
        ] {
            assert!(!message.contains('/'));
            assert!(!message.contains("state.json"));
            assert!(!message.contains("settings.json"));
        }
    }

    #[test]
    fn notification_test_only_succeeds_if_submitted() {
        let diagnostics = Diagnostics::unavailable();
        assert_eq!(notification_test_result(true, &diagnostics), Ok(()));
        assert_eq!(
            notification_test_result(false, &diagnostics),
            Err(NOTIFICATION_TEST_FAILED.to_owned())
        );
    }

    #[test]
    fn diagnostics_destination_cancel_is_not_an_error() {
        assert_eq!(local_destination(None), Ok(None));
    }

    #[test]
    fn diagnostics_destination_accepts_local_paths() {
        let selected = FilePath::Path(std::path::PathBuf::from("breather-diagnostics.json"));
        assert_eq!(
            local_destination(Some(selected)),
            Ok(Some("breather-diagnostics.json".to_owned()))
        );
    }

    #[test]
    fn diagnostics_destination_rejects_non_local_urls_generically() {
        let selected = FilePath::Url("https://example.invalid/report.json".parse().unwrap());
        assert_eq!(
            local_destination(Some(selected)),
            Err(SAVE_DIALOG_UNAVAILABLE.to_owned())
        );
    }
}
