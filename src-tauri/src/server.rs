use crate::messages::get_reminder;
use crate::rules::{character_state, claim_fatigue_reminder};
use crate::state::{ActivityEventKind, EventOutcome, SaveError, SaveStatus, StateManager};
use axum::{
    extract::State as AxumState,
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
#[cfg(not(target_os = "macos"))]
use tauri_plugin_notification::NotificationExt;

pub struct ServerState {
    pub state_mgr: Arc<StateManager>,
    pub monitoring_enabled: Arc<AtomicBool>,
    pub app_handle: AppHandle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveStateError {
    PersistenceDisabled,
    WritePending,
}

impl SaveStateError {
    /// A real write failure can be retried while the app keeps its dirty
    /// in-memory state alive. PersistenceDisabled is different: it is an
    /// intentional safety mode that requires a restart after repair.
    pub fn should_prevent_exit(self) -> bool {
        matches!(self, Self::WritePending)
    }
}

impl std::fmt::Display for SaveStateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PersistenceDisabled => formatter.write_str(
                "History saving is disabled until Breather is restarted after the history file is repaired.",
            ),
            Self::WritePending => formatter.write_str(
                "Breather couldn't save your history yet; it will retry automatically.",
            ),
        }
    }
}

/// Bind before state is loaded so only the process that wins the listener can
/// become the state-file owner.
pub fn bind_listener() -> io::Result<std::net::TcpListener> {
    let listener = std::net::TcpListener::bind("127.0.0.1:17422")?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Start the HTTP server on localhost:17422 for receiving hook events.
pub async fn start_server(
    listener: io::Result<std::net::TcpListener>,
    state_mgr: Arc<StateManager>,
    monitoring_enabled: Arc<AtomicBool>,
    app_handle: AppHandle,
) {
    let listener = match listener.and_then(tokio::net::TcpListener::from_std) {
        Ok(listener) => listener,
        Err(e) => {
            log::error!("Cannot bind port 17422: {}", e);
            send_notification(
                &app_handle,
                "Breather",
                "Port 17422 is in use. Another Breather instance is already running.",
            );
            // Give the notification a moment to dispatch, then exit.
            // We can't keep running: without the port, session tracking is dead.
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            app_handle.exit(1);
            return;
        }
    };

    log::info!("Breather server listening on 127.0.0.1:17422");

    let server_state = Arc::new(ServerState {
        state_mgr,
        monitoring_enabled,
        app_handle,
    });
    let app = Router::new()
        .route("/event", post(handle_event))
        .route("/status", get(handle_status))
        .with_state(server_state);

    axum::serve(listener, app).await.ok();
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HookEventPayload {
    v: u8,
    event: ActivityEventKind,
    source_id: Option<String>,
    turn_id: Option<String>,
}

impl HookEventPayload {
    fn is_valid(&self) -> bool {
        self.v == 1
            && self.source_id.as_deref().is_none_or(is_opaque_id)
            && self.turn_id.as_deref().is_none_or(is_opaque_id)
            && (self.turn_id.is_none() || self.source_id.is_some())
    }
}

fn is_opaque_id(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn record_event_if_enabled(
    state_mgr: &StateManager,
    monitoring_enabled: &AtomicBool,
    body: &HookEventPayload,
) -> Result<Option<EventOutcome>, StatusCode> {
    if !monitoring_enabled.load(Ordering::Acquire) {
        return Ok(None);
    }
    if !body.is_valid() {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(Some(state_mgr.record_event(
        body.event,
        body.source_id.as_deref(),
        body.turn_id.as_deref(),
    )))
}

/// POST /event: called by the two privacy-minimized Claude lifecycle hooks.
async fn handle_event(
    AxumState(server): AxumState<Arc<ServerState>>,
    Json(body): Json<HookEventPayload>,
) -> StatusCode {
    let outcome =
        match record_event_if_enabled(&server.state_mgr, &server.monitoring_enabled, &body) {
            Ok(Some(outcome)) => outcome,
            Ok(None) => return StatusCode::OK,
            Err(status) => return status,
        };

    // Claiming and writing the cooldown happen under the same state lock.
    // If several Claude windows finish together, at most one receives the
    // notification ticket.
    let reminder = outcome
        .should_check_fatigue
        .then(|| claim_fatigue_reminder(&server.state_mgr))
        .flatten();

    let save_result = save_state_or_notify(&server.state_mgr, &server.app_handle);

    if outcome.accepted {
        // The in-memory state remains authoritative while a failed write is
        // waiting for retry, so keep the visible UI in sync either way.
        server.app_handle.emit("session-updated", ()).ok();
    }
    if let Some(trigger) = reminder {
        // A claimed reminder must not become a phantom merely because the same
        // event hit a temporary disk error. The state stays dirty and the
        // hook still receives 500 so the save problem remains visible.
        let message = get_reminder(&trigger.severity, &trigger.reason);
        send_notification(&server.app_handle, "Breather", message);
    }

    if save_result.is_err() {
        // The event is still retained in memory and remains dirty, so a later
        // event can retry. A non-success response keeps the hook from
        // mistaking an in-memory-only update for safely stored history.
        log::debug!("hook event retained in memory pending a save retry");
        return StatusCode::INTERNAL_SERVER_ERROR;
    }
    StatusCode::OK
}

/// Persist pending state and report a runtime disk failure to the user once.
/// Returning a Result prevents command callers from treating an unsaved
/// preference change as successfully persisted.
pub fn save_state_or_notify(
    state_mgr: &StateManager,
    app_handle: &AppHandle,
) -> Result<SaveStatus, SaveStateError> {
    report_save_result(state_mgr.save(), app_handle)
}

/// Apply and persist a preference as one transaction. StateManager rolls the
/// in-memory value back before this reports a failed command to the frontend.
pub fn set_intensity_or_notify(
    state_mgr: &StateManager,
    app_handle: &AppHandle,
    level: u8,
) -> Result<SaveStatus, SaveStateError> {
    report_save_result(state_mgr.set_intensity_and_save(level), app_handle)
}

fn report_save_result(
    result: Result<SaveStatus, SaveError>,
    app_handle: &AppHandle,
) -> Result<SaveStatus, SaveStateError> {
    match result {
        Ok(SaveStatus::Disabled) => {
            log::debug!("state save skipped because persistence is disabled");
            Err(SaveStateError::PersistenceDisabled)
        }
        Ok(status) => Ok(status),
        Err(error) => {
            log::warn!("state save failed; pending changes will be retried: {error}");
            if error.should_notify_user() {
                send_notification(
                    app_handle,
                    "Breather couldn't save your history",
                    "Your saved history was not discarded. Breather will keep trying to save new activity. Check that your disk has free space if this continues.",
                );
            }
            Err(SaveStateError::WritePending)
        }
    }
}

/// GET /status: returns current session stats as JSON.
async fn handle_status(AxumState(server): AxumState<Arc<ServerState>>) -> Json<Value> {
    let character = character_state(&server.state_mgr);
    match server.state_mgr.get_stats() {
        Some(stats) => {
            let mut v = json!(stats);
            v["character"] = json!(character);
            Json(v)
        }
        None => Json(json!({"active": false, "character": character})),
    }
}

/// Send a notification. On macOS we route through `mac-notification-sys`
/// directly so we can react to clicks (the Tauri plugin discards the
/// user's response). Clicking the notification shows the main window.
pub fn send_notification(app: &AppHandle, title: &str, body: &str) {
    let app = app.clone();
    let title = title.to_string();
    let body = body.to_string();

    #[cfg(target_os = "macos")]
    std::thread::spawn(move || {
        let result = mac_notification_sys::Notification::default()
            .title(&title)
            .message(&body)
            .send();
        match result {
            Ok(mac_notification_sys::NotificationResponse::Click) => {
                log::info!("notification clicked: {}", title);
                let for_main = app.clone();
                let _ = app.run_on_main_thread(move || {
                    if let Some(w) = for_main.get_webview_window("main") {
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                });
            }
            Ok(_) => log::info!("notification dismissed: {}", title),
            Err(e) => log::error!("notification failed: {}: {}", title, e),
        }
    });

    #[cfg(not(target_os = "macos"))]
    {
        match app
            .notification()
            .builder()
            .title(&title)
            .body(&body)
            .show()
        {
            Ok(_) => log::info!("notification dispatched: {}", title),
            Err(e) => log::error!("notification failed: {}: {}", title, e),
        }
    }
}

/// Bind the notification system to our app bundle identifier once at startup.
/// This ensures notifications show the Breather icon and tie back to this app
/// rather than appearing as an anonymous "Script Editor" notification.
#[cfg(target_os = "macos")]
pub fn init_macos_notifications(bundle_id: &str) {
    if let Err(e) = mac_notification_sys::set_application(bundle_id) {
        log::warn!("set_application failed: {}", e);
    }
}

/// Format duration in minutes as a human-readable string.
pub fn format_duration(minutes: u32) -> String {
    if minutes == 0 {
        return "<1m".to_string();
    }
    if minutes < 60 {
        return format!("{}m", minutes);
    }
    let h = minutes / 60;
    let m = minutes % 60;
    if m == 0 {
        format!("{}h", h)
    } else {
        format!("{}h {}m", h, m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_duration_cases() {
        assert_eq!(format_duration(0), "<1m");
        assert_eq!(format_duration(1), "1m");
        assert_eq!(format_duration(59), "59m");
        assert_eq!(format_duration(60), "1h");
        assert_eq!(format_duration(61), "1h 1m");
        assert_eq!(format_duration(90), "1h 30m");
        assert_eq!(format_duration(120), "2h");
        assert_eq!(format_duration(125), "2h 5m");
        assert_eq!(format_duration(599), "9h 59m");
    }

    #[test]
    fn only_retryable_write_failures_prevent_exit() {
        assert!(SaveStateError::WritePending.should_prevent_exit());
        assert!(!SaveStateError::PersistenceDisabled.should_prevent_exit());
    }

    #[test]
    fn hook_payload_accepts_only_the_minimal_opaque_schema() {
        let valid: HookEventPayload = serde_json::from_value(json!({
            "v": 1,
            "event": "UserPromptSubmit",
            "source_id": "0123456789abcdef0123456789abcdef",
            "turn_id": "abcdef0123456789abcdef0123456789"
        }))
        .unwrap();
        assert!(valid.is_valid());

        let missing_optional_ids: HookEventPayload = serde_json::from_value(json!({
            "v": 1,
            "event": "Stop",
            "source_id": null,
            "turn_id": null
        }))
        .unwrap();
        assert!(missing_optional_ids.is_valid());

        let raw_identifier: HookEventPayload = serde_json::from_value(json!({
            "v": 1,
            "event": "Stop",
            "source_id": "raw-claude-session-id",
            "turn_id": null
        }))
        .unwrap();
        assert!(!raw_identifier.is_valid());

        assert!(serde_json::from_value::<HookEventPayload>(json!({
            "v": 1,
            "event": "Stop",
            "source_id": null,
            "turn_id": null,
            "prompt": "must never reach the app"
        }))
        .is_err());
    }

    #[test]
    fn disabled_monitoring_accepts_an_event_without_recording_it() {
        let state_mgr = StateManager::with_data_dir(std::path::PathBuf::from("unused-test-dir"));
        let monitoring_enabled = AtomicBool::new(false);
        let body = HookEventPayload {
            v: 1,
            event: ActivityEventKind::UserPromptSubmit,
            source_id: Some("0123456789abcdef0123456789abcdef".into()),
            turn_id: Some("abcdef0123456789abcdef0123456789".into()),
        };

        let outcome = record_event_if_enabled(&state_mgr, &monitoring_enabled, &body).unwrap();

        assert!(outcome.is_none());
        assert!(state_mgr.state.lock().unwrap().current_session.is_none());
    }
}
