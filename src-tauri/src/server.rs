use crate::diagnostics::{DiagnosticEvent, Diagnostics};
use crate::hook_install::{self, AuthToken};
use crate::messages::get_reminder;
use crate::rules::{character_state, claim_fatigue_reminder, ReminderClaim};
use crate::state::{
    ActivityEventKind, EventOutcome, MonitoringProvider, SaveError, SaveStatus, StateManager,
};
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, State as AxumState},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Extension, Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};
#[cfg(not(target_os = "macos"))]
use tauri_plugin_notification::NotificationExt;

pub struct ServerState {
    pub state_mgr: Arc<StateManager>,
    pub monitoring_enabled: Arc<AtomicBool>,
    pub app_handle: AppHandle,
}

const SIGNATURE_HEADER_NAME: &str = "x-breather-signature";
const AUTH_VERSION_HEADER_NAME: &str = "x-breather-auth-version";
const SENT_AT_HEADER_NAME: &str = "x-breather-sent-at";
const NONCE_HEADER_NAME: &str = "x-breather-nonce";
const AUTH_PROTOCOL_DOMAIN: &[u8] = b"breather-http-auth-v1";
const EVENT_PAYLOAD_VERSION: u8 = 2;
const CODEX_EVENT_PAYLOAD_VERSION: u8 = 3;
const STATUS_AUTH_VERSION: u8 = 1;
const AUTH_MAX_AGE_SECONDS: i64 = 30;
const AUTH_MAX_FUTURE_SECONDS: i64 = 5;
const NONCE_CACHE_CAPACITY: usize = 4_096;
const MAX_EVENT_BODY_BYTES: usize = 4 * 1_024;

struct RequestAuthenticator {
    token: AuthToken,
    nonces: Mutex<NonceCache>,
}

impl RequestAuthenticator {
    fn new(token: AuthToken) -> Self {
        Self {
            token,
            nonces: Mutex::new(NonceCache::default()),
        }
    }

    fn verifies_signature(
        &self,
        headers: &HeaderMap,
        method: &str,
        path: &str,
        body: &[u8],
    ) -> bool {
        let Some(signature) = single_header(headers, SIGNATURE_HEADER_NAME) else {
            return false;
        };
        let message = authenticated_request_message(method, path, body);
        self.token.verify_hmac_sha256(&message, signature)
    }

    fn consume_fresh_nonce(&self, sent_at: i64, nonce: &str, now: i64) -> bool {
        if !is_lower_hex(nonce, 32)
            || sent_at < now.saturating_sub(AUTH_MAX_AGE_SECONDS)
            || sent_at > now.saturating_add(AUTH_MAX_FUTURE_SECONDS)
        {
            return false;
        }
        self.nonces
            .lock()
            .is_ok_and(|mut cache| cache.consume(nonce, now))
    }
}

#[derive(Default)]
struct NonceCache {
    ordered: VecDeque<(String, i64)>,
    present: HashSet<String>,
}

impl NonceCache {
    fn consume(&mut self, nonce: &str, now: i64) -> bool {
        while self
            .ordered
            .front()
            .is_some_and(|(_, expires_at)| *expires_at < now)
        {
            if let Some((expired, _)) = self.ordered.pop_front() {
                self.present.remove(&expired);
            }
        }
        if self.present.contains(nonce) || self.ordered.len() >= NONCE_CACHE_CAPACITY {
            return false;
        }
        let expires_at = now
            .saturating_add(AUTH_MAX_AGE_SECONDS)
            .saturating_add(AUTH_MAX_FUTURE_SECONDS);
        let nonce = nonce.to_owned();
        self.present.insert(nonce.clone());
        self.ordered.push_back((nonce, expires_at));
        true
    }
}

fn authenticated_request_message(method: &str, path: &str, body: &[u8]) -> Vec<u8> {
    let mut message =
        Vec::with_capacity(AUTH_PROTOCOL_DOMAIN.len() + method.len() + path.len() + body.len() + 3);
    message.extend_from_slice(AUTH_PROTOCOL_DOMAIN);
    message.push(0);
    message.extend_from_slice(method.as_bytes());
    message.push(0);
    message.extend_from_slice(path.as_bytes());
    message.push(0);
    message.extend_from_slice(body);
    message
}

fn single_header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    value.to_str().ok()
}

fn is_lower_hex(value: &str, expected_len: usize) -> bool {
    value.len() == expected_len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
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
            log::error!("Cannot bind port 17422: {e}");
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

    let auth_token = match hook_install::load_or_create_auth_token() {
        Ok(token) => token,
        Err(error) => {
            log::error!("Cannot secure the local Breather server: {error}");
            send_notification(
                &app_handle,
                "Breather setup needs attention",
                "Breather could not secure its local connection. Repair the Breather data folder, then reopen the app.",
            );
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
    let authenticator = Arc::new(RequestAuthenticator::new(auth_token));
    let app = Router::new()
        .route("/event", post(handle_event))
        .route("/status", get(handle_status))
        .layer(DefaultBodyLimit::max(MAX_EVENT_BODY_BYTES))
        .layer(Extension(authenticator))
        .with_state(server_state);

    axum::serve(listener, app).await.ok();
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HookEventPayload {
    v: u8,
    provider: Option<MonitoringProvider>,
    event: ActivityEventKind,
    source_id: Option<String>,
    turn_id: Option<String>,
    sent_at: i64,
    nonce: String,
}

impl HookEventPayload {
    fn provider(&self) -> MonitoringProvider {
        self.provider.unwrap_or(MonitoringProvider::Claude)
    }

    fn is_valid(&self) -> bool {
        let valid_protocol = match (self.v, self.provider) {
            (EVENT_PAYLOAD_VERSION, None) => matches!(
                self.event,
                ActivityEventKind::UserPromptSubmit | ActivityEventKind::Stop
            ),
            (CODEX_EVENT_PAYLOAD_VERSION, Some(MonitoringProvider::Codex)) => {
                self.source_id.is_some()
                    && if self.event == ActivityEventKind::SessionEnd {
                        self.turn_id.is_none()
                    } else {
                        self.turn_id.is_some()
                    }
            }
            _ => false,
        };
        valid_protocol
            && self.source_id.as_deref().is_none_or(is_opaque_id)
            && self.turn_id.as_deref().is_none_or(is_opaque_id)
            && (self.turn_id.is_none() || self.source_id.is_some())
            && is_lower_hex(&self.nonce, 32)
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
    let provider = body.provider();
    // Defense in depth: even identical externally supplied opaque IDs cannot
    // collide with legacy Claude receipts or outstanding work.
    let source_id = body.source_id.as_ref().map(|id| match provider {
        MonitoringProvider::Claude => id.clone(),
        MonitoringProvider::Codex => format!("codex:{id}"),
    });
    let turn_id = body.turn_id.as_ref().map(|id| match provider {
        MonitoringProvider::Claude => id.clone(),
        MonitoringProvider::Codex => format!("codex:{id}"),
    });
    Ok(state_mgr.record_provider_event_when_enabled(
        provider,
        body.event,
        source_id.as_deref(),
        turn_id.as_deref(),
    ))
}

fn authenticate_event_request_at(
    authenticator: &RequestAuthenticator,
    headers: &HeaderMap,
    raw_body: &[u8],
    now: i64,
) -> Result<HookEventPayload, StatusCode> {
    if raw_body.len() > MAX_EVENT_BODY_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    if !authenticator.verifies_signature(headers, "POST", "/event", raw_body) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let body: HookEventPayload =
        serde_json::from_slice(raw_body).map_err(|_| StatusCode::UNAUTHORIZED)?;
    if !body.is_valid() || !authenticator.consume_fresh_nonce(body.sent_at, &body.nonce, now) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(body)
}

fn process_event_at(
    state_mgr: &StateManager,
    monitoring_enabled: &AtomicBool,
    authenticator: &RequestAuthenticator,
    headers: &HeaderMap,
    raw_body: &[u8],
    now: i64,
    on_connected: impl FnOnce(),
) -> Result<Option<EventOutcome>, StatusCode> {
    let was_enabled = monitoring_enabled.load(Ordering::Acquire);
    let body = authenticate_event_request_at(authenticator, headers, raw_body, now)?;
    if let (MonitoringProvider::Codex, Some(source_id)) =
        (body.provider(), body.source_id.as_deref())
    {
        if state_mgr.observe_codex_signal(body.event, source_id, body.turn_id.as_deref()) {
            on_connected();
        }
    }
    // Start may run as soon as the UI sees the verified pair. A setup reply
    // received before Start must still never enter the activity ledger.
    if !was_enabled {
        return Ok(None);
    }
    record_event_if_enabled(state_mgr, monitoring_enabled, &body)
}

fn current_unix_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

/// POST /event: called by privacy-minimized local lifecycle hooks.
async fn handle_event(
    AxumState(server): AxumState<Arc<ServerState>>,
    Extension(authenticator): Extension<Arc<RequestAuthenticator>>,
    headers: HeaderMap,
    raw_body: Bytes,
) -> StatusCode {
    let generation = server.state_mgr.monitoring_generation();
    let outcome = match process_event_at(
        &server.state_mgr,
        &server.monitoring_enabled,
        &authenticator,
        &headers,
        &raw_body,
        current_unix_seconds(),
        || {
            server
                .app_handle
                .state::<Arc<Diagnostics>>()
                .record(DiagnosticEvent::CodexConnected);
            server.app_handle.emit("monitoring-status-updated", ()).ok();
        },
    ) {
        Ok(Some(outcome)) => outcome,
        Ok(None) => return StatusCode::OK,
        Err(status) => return status,
    };

    // Claiming and writing the cooldown happen under the same state lock.
    // If several coding windows finish together, at most one receives the
    // notification ticket.
    let reminder = outcome
        .should_check_fatigue
        .then(|| claim_fatigue_reminder(&server.state_mgr, generation))
        .flatten();

    let save_result = save_state_or_notify(&server.state_mgr, &server.app_handle);

    if outcome.accepted {
        // The in-memory state remains authoritative while a failed write is
        // waiting for retry, so keep the visible UI in sync either way.
        server.app_handle.emit("session-updated", ()).ok();
    }
    if let Some(claim) = reminder {
        // A claimed reminder must not become a phantom merely because the same
        // event hit a temporary disk error. The state stays dirty and the
        // hook still receives 500 so the save problem remains visible.
        std::thread::spawn(move || {
            let message = get_reminder(&claim.trigger.severity, &claim.trigger.reason);
            let mut submitted = false;
            let attempted = server.state_mgr.dispatch_if_monitoring(generation, || {
                submitted = send_notification_now(&server.app_handle, "Breather", message);
            });
            if !submitted {
                if attempted {
                    server
                        .app_handle
                        .state::<Arc<Diagnostics>>()
                        .record(DiagnosticEvent::NotificationFailed);
                }
                let failed_at = attempted.then(|| chrono::Utc::now().timestamp_millis());
                if release_unsent_reminder(&server.state_mgr, &claim, failed_at) {
                    let _ = save_state_or_notify(&server.state_mgr, &server.app_handle);
                }
            }
        });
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

/// Called only after dispatch releases the monitoring lock. A cancelled
/// worker must not undo a newer claim or recreate a deleted work block.
fn release_unsent_reminder(
    state_mgr: &StateManager,
    claim: &ReminderClaim,
    failed_at: Option<i64>,
) -> bool {
    let mut state = state_mgr.state.lock().unwrap();
    let Some(session) = state.current_session.as_mut() else {
        return false;
    };
    if session.start_time != claim.session_start
        || session.last_reminder_time != Some(claim.claimed_at)
    {
        return false;
    }

    // Pause/disconnect restores the original cooldown. An explicit OS error
    // backs off for one minute, then waits for another eligible reply.
    session.last_reminder_time = claim.previous_last;
    session.reminder_cooldown_until = failed_at
        .map(|at| at.saturating_add(60_000))
        .max(claim.previous_cooldown);
    state_mgr.mark_dirty();
    true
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

fn status_auth_body(version: u8, sent_at: i64, nonce: &str) -> String {
    format!(r#"{{"v":{version},"sent_at":{sent_at},"nonce":"{nonce}"}}"#)
}

fn verify_status_request_at(
    authenticator: &RequestAuthenticator,
    headers: &HeaderMap,
    now: i64,
) -> bool {
    let Some(version) = single_header(headers, AUTH_VERSION_HEADER_NAME) else {
        return false;
    };
    if version != STATUS_AUTH_VERSION.to_string() {
        return false;
    }
    let Some(sent_at) = single_header(headers, SENT_AT_HEADER_NAME) else {
        return false;
    };
    if sent_at.is_empty() || !sent_at.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let Ok(sent_at) = sent_at.parse::<i64>() else {
        return false;
    };
    let Some(nonce) = single_header(headers, NONCE_HEADER_NAME) else {
        return false;
    };
    if !is_lower_hex(nonce, 32) {
        return false;
    }
    let body = status_auth_body(STATUS_AUTH_VERSION, sent_at, nonce);
    authenticator.verifies_signature(headers, "GET", "/status", body.as_bytes())
        && authenticator.consume_fresh_nonce(sent_at, nonce, now)
}

/// GET /status: returns current session stats as JSON.
async fn handle_status(
    AxumState(server): AxumState<Arc<ServerState>>,
    Extension(authenticator): Extension<Arc<RequestAuthenticator>>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    if !verify_status_request_at(&authenticator, &headers, current_unix_seconds()) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let character = character_state(&server.state_mgr);
    Ok(match server.state_mgr.get_stats() {
        Some(stats) => {
            let mut v = json!(stats);
            v["character"] = json!(character);
            Json(v)
        }
        None => Json(json!({"active": false, "character": character})),
    })
}

/// Send a notification. On macOS we route through `mac-notification-sys`
/// directly so we can react to clicks (the Tauri plugin discards the
/// user's response). Clicking the notification shows the main window.
pub fn send_notification(app: &AppHandle, title: &str, body: &str) {
    let app = app.clone();
    let title = title.to_string();
    let body = body.to_string();

    std::thread::spawn(move || {
        send_notification_now(&app, &title, &body);
    });
}

/// Session summaries also recheck consent inside the worker,
/// immediately before submitting to macOS. Setup and test notices are separate.
pub fn send_monitoring_notification(
    app: &AppHandle,
    state_mgr: &Arc<StateManager>,
    generation: u64,
    title: &str,
    body: &str,
) {
    let app = app.clone();
    let state_mgr = state_mgr.clone();
    let title = title.to_owned();
    let body = body.to_owned();
    std::thread::spawn(move || {
        state_mgr.dispatch_if_monitoring(generation, || {
            send_notification_now(&app, &title, &body);
        });
    });
}

/// Success means the OS accepted the request, not that a banner was seen.
/// Dismissal and Focus mode must never trigger retries.
pub(crate) fn send_notification_now(app: &AppHandle, title: &str, body: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        let result = mac_notification_sys::Notification::default()
            .title(title)
            .message(body)
            .wait_for_click(false)
            .send();
        match result {
            Ok(mac_notification_sys::NotificationResponse::Click) => {
                log::info!("notification clicked: {title}");
                let for_main = app.clone();
                let _ = app.run_on_main_thread(move || {
                    if let Some(w) = for_main.get_webview_window("main") {
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                });
            }
            Ok(_) => log::info!("notification submitted: {title}"),
            Err(e) => {
                log::error!("notification failed: {title}: {e}");
                return false;
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        match app.notification().builder().title(title).body(body).show() {
            Ok(_) => log::info!("notification dispatched: {}", title),
            Err(e) => {
                log::error!("notification failed: {}: {}", title, e);
                return false;
            }
        }
    }
    true
}

/// Bind the notification system to our app bundle identifier once at startup.
/// This ensures notifications show the Breather icon and tie back to this app
/// rather than appearing as an anonymous "Script Editor" notification.
#[cfg(target_os = "macos")]
pub fn init_macos_notifications(bundle_id: &str) {
    if let Err(e) = mac_notification_sys::set_application(bundle_id) {
        log::warn!("set_application failed: {e}");
    }
}

/// Format duration in minutes as a human-readable string.
pub fn format_duration(minutes: u32) -> String {
    if minutes == 0 {
        return "<1m".to_string();
    }
    if minutes < 60 {
        return format!("{minutes}m");
    }
    let h = minutes / 60;
    let m = minutes % 60;
    if m == 0 {
        format!("{h}h")
    } else {
        format!("{h}h {m}m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_first_notification_can_be_claimed_again_only_after_backoff() {
        let manager = StateManager::with_data_dir("unused-reminder-test".into());
        {
            let mut state = manager.state.lock().unwrap();
            state.monitoring_enabled = true;
            state.monitoring_configured = true;
            state.current_session = Some(crate::state::SessionState {
                continuous_active_ms: 45 * 60_000,
                ..Default::default()
            });
        }
        let claim = claim_fatigue_reminder(&manager, manager.monitoring_generation()).unwrap();
        let failed_at = claim.claimed_at + 10;
        assert!(release_unsent_reminder(&manager, &claim, Some(failed_at)));
        assert!(crate::rules::check_fatigue_at(&manager, failed_at + 59_999, 12).is_none());
        assert!(crate::rules::check_fatigue_at(&manager, failed_at + 60_000, 12).is_some());
    }

    #[test]
    fn cancelled_notification_restores_only_its_own_reservation() {
        let manager = StateManager::with_data_dir("unused-cancel-test".into());
        {
            let mut state = manager.state.lock().unwrap();
            state.monitoring_enabled = true;
            state.monitoring_configured = true;
            state.current_session = Some(crate::state::SessionState {
                start_time: 1,
                continuous_active_ms: 240 * 60_000,
                last_reminder_time: Some(100),
                reminder_cooldown_until: Some(200),
                ..Default::default()
            });
        }
        let claim = claim_fatigue_reminder(&manager, manager.monitoring_generation()).unwrap();
        assert!(release_unsent_reminder(&manager, &claim, None));
        assert!(!release_unsent_reminder(&manager, &claim, None));
        let mut state = manager.state.lock().unwrap();
        let session = state.current_session.as_mut().unwrap();
        assert_eq!(session.last_reminder_time, Some(100));
        assert_eq!(session.reminder_cooldown_until, Some(200));
        session.start_time += 1;
        session.last_reminder_time = Some(claim.claimed_at);
        drop(state);
        assert!(!release_unsent_reminder(&manager, &claim, None));
    }

    fn test_auth_token() -> crate::hook_install::AuthToken {
        let directory = std::env::temp_dir().join(format!(
            "breather-server-auth-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let token_path = directory.join(crate::hook_install::AUTH_TOKEN_FILE_NAME);
        let (token, _) = crate::hook_install::load_or_create_auth_token_at(&token_path).unwrap();
        token
    }

    fn signature_headers(
        token: &crate::hook_install::AuthToken,
        method: &str,
        path: &str,
        body: &[u8],
    ) -> HeaderMap {
        let mut headers = HeaderMap::new();
        let message = authenticated_request_message(method, path, body);
        headers.insert(
            SIGNATURE_HEADER_NAME,
            token.sign_hmac_hex_for_test(&message).parse().unwrap(),
        );
        headers
    }

    fn event_body(sent_at: i64, nonce: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "v": 2,
            "event": "UserPromptSubmit",
            "source_id": "0123456789abcdef0123456789abcdef",
            "turn_id": "abcdef0123456789abcdef0123456789",
            "sent_at": sent_at,
            "nonce": nonce,
        }))
        .unwrap()
    }

    fn codex_event_value(event: &str, nonce: &str) -> Value {
        json!({
            "v": 3,
            "provider": "codex",
            "event": event,
            "source_id": "0123456789abcdef0123456789abcdef",
            "turn_id": if event == "SessionEnd" { Value::Null } else { json!("abcdef0123456789abcdef0123456789") },
            "sent_at": 1_700_000_000,
            "nonce": nonce,
        })
    }

    #[test]
    fn codex_protocol_requires_explicit_provider_and_exact_lifecycle_identifiers() {
        for event in ["UserPromptSubmit", "Stop", "Interrupt", "SessionEnd"] {
            let value = codex_event_value(event, "00000000000000000000000000000001");
            let parsed: HookEventPayload = serde_json::from_value(value.clone()).unwrap();
            assert!(parsed.is_valid());
            for (field, replacement) in [
                ("v", json!(2)),
                ("provider", json!("claude")),
                ("provider", Value::Null),
                ("source_id", Value::Null),
                ("source_id", json!("raw-session-id")),
                (
                    "turn_id",
                    if event == "SessionEnd" {
                        json!("abcdef0123456789abcdef0123456789")
                    } else {
                        Value::Null
                    },
                ),
            ] {
                let mut invalid = value.clone();
                invalid[field] = replacement;
                let parsed: HookEventPayload = serde_json::from_value(invalid).unwrap();
                assert!(!parsed.is_valid(), "invalid {field} accepted for {event}");
            }
        }
        for event in ["Interrupt", "SessionEnd"] {
            let mut legacy: Value = serde_json::from_slice(&event_body(
                1_700_000_000,
                "00000000000000000000000000000002",
            ))
            .unwrap();
            legacy["event"] = json!(event);
            assert!(!serde_json::from_value::<HookEventPayload>(legacy)
                .unwrap()
                .is_valid());
        }
    }

    #[test]
    fn only_authenticated_codex_events_confirm_connection_even_while_paused() {
        let now = 1_700_000_000;
        let token = test_auth_token();
        let authenticator = RequestAuthenticator::new(token.clone());
        let manager = StateManager::with_data_dir(std::path::PathBuf::from("unused-signal-test"));
        let enabled = AtomicBool::new(false);
        let body = serde_json::to_vec(&codex_event_value(
            "UserPromptSubmit",
            "00000000000000000000000000000001",
        ))
        .unwrap();
        assert!(process_event_at(
            &manager,
            &enabled,
            &authenticator,
            &HeaderMap::new(),
            &body,
            now,
            || panic!("unauthenticated event must not verify setup"),
        )
        .is_err());
        assert_eq!(manager.codex_signal_at(), None);
        let mut malformed = codex_event_value("Stop", "00000000000000000000000000000002");
        malformed["turn_id"] = Value::Null;
        let malformed = serde_json::to_vec(&malformed).unwrap();
        let headers = signature_headers(&token, "POST", "/event", &malformed);
        assert!(process_event_at(
            &manager,
            &enabled,
            &authenticator,
            &headers,
            &malformed,
            now,
            || panic!("malformed event must not verify setup"),
        )
        .is_err());
        assert_eq!(manager.codex_signal_at(), None);

        let headers = signature_headers(&token, "POST", "/event", &body);
        assert!(process_event_at(
            &manager,
            &enabled,
            &authenticator,
            &headers,
            &body,
            now,
            || panic!("submit alone must not verify setup")
        )
        .unwrap()
        .is_none());
        assert!(manager.codex_signal_at().is_some());
        assert!(!manager.codex_connection_verified());
        let stop = serde_json::to_vec(&codex_event_value(
            "Stop",
            "00000000000000000000000000000004",
        ))
        .unwrap();
        let headers = signature_headers(&token, "POST", "/event", &stop);
        assert!(process_event_at(
            &manager,
            &enabled,
            &authenticator,
            &headers,
            &stop,
            now,
            || {
                // Simulate Start racing the return of the setup response.
                enabled.store(true, Ordering::Release);
                manager.state.lock().unwrap().monitoring_enabled = true;
            }
        )
        .unwrap()
        .is_none());
        assert!(enabled.swap(false, Ordering::AcqRel));
        assert!(manager.codex_connection_verified());
        assert!(manager.state.lock().unwrap().current_session.is_none());
        assert!(manager
            .state
            .lock()
            .unwrap()
            .recent_terminal_receipts
            .is_empty());
        manager.reset_codex_signal();
        assert!(!manager.codex_connection_verified());
        let legacy = event_body(now, "00000000000000000000000000000003");
        let headers = signature_headers(&token, "POST", "/event", &legacy);
        assert!(process_event_at(
            &manager,
            &enabled,
            &authenticator,
            &headers,
            &legacy,
            now,
            || panic!("legacy events cannot verify Codex")
        )
        .unwrap()
        .is_none());
        assert_eq!(manager.codex_signal_at(), None);
    }

    #[test]
    fn inactive_claude_events_are_ignored_and_codex_ids_cannot_close_legacy_turns() {
        let manager = StateManager::with_data_dir(std::path::PathBuf::from("unused-provider-test"));
        manager.state.lock().unwrap().monitoring_enabled = true;
        let enabled = AtomicBool::new(true);
        let legacy: HookEventPayload = serde_json::from_slice(&event_body(
            1_700_000_000,
            "00000000000000000000000000000001",
        ))
        .unwrap();
        assert!(record_event_if_enabled(&manager, &enabled, &legacy)
            .unwrap()
            .is_none());
        assert!(manager.state.lock().unwrap().current_session.is_none());

        manager.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            legacy.source_id.as_deref(),
            legacy.turn_id.as_deref(),
            chrono::Utc::now().timestamp_millis(),
        );
        let codex: HookEventPayload = serde_json::from_value(codex_event_value(
            "UserPromptSubmit",
            "00000000000000000000000000000002",
        ))
        .unwrap();
        assert!(
            record_event_if_enabled(&manager, &enabled, &codex)
                .unwrap()
                .unwrap()
                .accepted
        );
        {
            let state = manager.state.lock().unwrap();
            let session = state.current_session.as_ref().unwrap();
            assert_eq!(session.interaction_count, 2);
            assert_eq!(session.in_flight.len(), 2);
            assert!(session.in_flight[1]
                .source_id
                .as_deref()
                .unwrap()
                .starts_with("codex:"));
        }
        let codex_stop: HookEventPayload = serde_json::from_value(codex_event_value(
            "Stop",
            "00000000000000000000000000000003",
        ))
        .unwrap();
        record_event_if_enabled(&manager, &enabled, &codex_stop).unwrap();
        let state = manager.state.lock().unwrap();
        let session = state.current_session.as_ref().unwrap();
        assert_eq!(session.in_flight.len(), 1);
        assert_eq!(session.in_flight[0].source_id, legacy.source_id);
    }

    fn status_headers(
        token: &crate::hook_install::AuthToken,
        sent_at: i64,
        nonce: &str,
    ) -> HeaderMap {
        let body = status_auth_body(STATUS_AUTH_VERSION, sent_at, nonce);
        let mut headers = signature_headers(token, "GET", "/status", body.as_bytes());
        headers.insert(
            AUTH_VERSION_HEADER_NAME,
            STATUS_AUTH_VERSION.to_string().parse().unwrap(),
        );
        headers.insert(SENT_AT_HEADER_NAME, sent_at.to_string().parse().unwrap());
        headers.insert(NONCE_HEADER_NAME, nonce.parse().unwrap());
        headers
    }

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
            "v": 2,
            "event": "UserPromptSubmit",
            "source_id": "0123456789abcdef0123456789abcdef",
            "turn_id": "abcdef0123456789abcdef0123456789",
            "sent_at": 1_700_000_000,
            "nonce": "00112233445566778899aabbccddeeff"
        }))
        .unwrap();
        assert!(valid.is_valid());

        let missing_optional_ids: HookEventPayload = serde_json::from_value(json!({
            "v": 2,
            "event": "Stop",
            "source_id": null,
            "turn_id": null,
            "sent_at": 1_700_000_000,
            "nonce": "00112233445566778899aabbccddeeff"
        }))
        .unwrap();
        assert!(missing_optional_ids.is_valid());

        let raw_identifier: HookEventPayload = serde_json::from_value(json!({
            "v": 2,
            "event": "Stop",
            "source_id": "raw-claude-session-id",
            "turn_id": null,
            "sent_at": 1_700_000_000,
            "nonce": "00112233445566778899aabbccddeeff"
        }))
        .unwrap();
        assert!(!raw_identifier.is_valid());

        assert!(serde_json::from_value::<HookEventPayload>(json!({
            "v": 2,
            "event": "Stop",
            "source_id": null,
            "turn_id": null,
            "sent_at": 1_700_000_000,
            "nonce": "00112233445566778899aabbccddeeff",
            "prompt": "must never reach the app"
        }))
        .is_err());
    }

    #[test]
    fn disabled_monitoring_accepts_an_event_without_recording_it() {
        let state_mgr = StateManager::with_data_dir(std::path::PathBuf::from("unused-test-dir"));
        let monitoring_enabled = AtomicBool::new(false);
        let body = HookEventPayload {
            v: 2,
            provider: None,
            event: ActivityEventKind::UserPromptSubmit,
            source_id: Some("0123456789abcdef0123456789abcdef".into()),
            turn_id: Some("abcdef0123456789abcdef0123456789".into()),
            sent_at: 1_700_000_000,
            nonce: "00112233445566778899aabbccddeeff".into(),
        };

        let outcome = record_event_if_enabled(&state_mgr, &monitoring_enabled, &body).unwrap();

        assert!(outcome.is_none());
        assert!(state_mgr.state.lock().unwrap().current_session.is_none());
    }

    #[test]
    fn durable_monitoring_gate_wins_over_a_stale_atomic_flag() {
        let state_mgr = StateManager::with_data_dir(std::path::PathBuf::from("unused-test-dir"));
        state_mgr.state.lock().unwrap().monitoring_provider = MonitoringProvider::Claude;
        let monitoring_enabled = AtomicBool::new(true);
        let body = HookEventPayload {
            v: 2,
            provider: None,
            event: ActivityEventKind::UserPromptSubmit,
            source_id: Some("0123456789abcdef0123456789abcdef".into()),
            turn_id: Some("abcdef0123456789abcdef0123456789".into()),
            sent_at: 1_700_000_000,
            nonce: "00112233445566778899aabbccddeeff".into(),
        };

        // The fast atomic gate can be stale during a concurrent Pause. The
        // state-backed gate is checked under the mutation mutex and must win.
        let outcome = record_event_if_enabled(&state_mgr, &monitoring_enabled, &body).unwrap();
        assert!(outcome.is_none());

        state_mgr.state.lock().unwrap().monitoring_enabled = true;
        let outcome = record_event_if_enabled(&state_mgr, &monitoring_enabled, &body)
            .unwrap()
            .unwrap();
        assert!(outcome.accepted);
    }

    #[test]
    fn signed_events_reject_tampering_time_errors_bad_fields_and_replay_without_extra_state() {
        let now = 1_700_000_000;
        let token = test_auth_token();
        let authenticator = RequestAuthenticator::new(token.clone());
        let state_mgr = StateManager::with_data_dir(std::path::PathBuf::from("unused-test-dir"));
        state_mgr.state.lock().unwrap().monitoring_enabled = true;
        state_mgr.state.lock().unwrap().monitoring_provider = MonitoringProvider::Claude;
        let monitoring_enabled = AtomicBool::new(true);

        let bounded_authenticator = RequestAuthenticator::new(token.clone());
        let bounded_body = event_body(now, "00000000000000000000000000000000");
        let mut oversized_body = bounded_body.clone();
        oversized_body.extend(std::iter::repeat_n(
            b' ',
            MAX_EVENT_BODY_BYTES + 1 - oversized_body.len(),
        ));
        let oversized_headers = signature_headers(&token, "POST", "/event", &oversized_body);
        assert!(matches!(
            authenticate_event_request_at(
                &bounded_authenticator,
                &oversized_headers,
                &oversized_body,
                now,
            ),
            Err(StatusCode::PAYLOAD_TOO_LARGE)
        ));
        let bounded_headers = signature_headers(&token, "POST", "/event", &bounded_body);
        assert!(authenticate_event_request_at(
            &bounded_authenticator,
            &bounded_headers,
            &bounded_body,
            now,
        )
        .is_ok());

        let signed = event_body(now, "00000000000000000000000000000001");
        let headers = signature_headers(&token, "POST", "/event", &signed);
        let tampered = String::from_utf8(signed)
            .unwrap()
            .replace("UserPromptSubmit", "Stop")
            .into_bytes();
        assert!(matches!(
            process_event_at(
                &state_mgr,
                &monitoring_enabled,
                &authenticator,
                &headers,
                &tampered,
                now,
                || {},
            ),
            Err(StatusCode::UNAUTHORIZED)
        ));

        for (sent_at, nonce) in [
            (
                now - AUTH_MAX_AGE_SECONDS - 1,
                "00000000000000000000000000000002",
            ),
            (
                now + AUTH_MAX_FUTURE_SECONDS + 1,
                "00000000000000000000000000000003",
            ),
        ] {
            let body = event_body(sent_at, nonce);
            let headers = signature_headers(&token, "POST", "/event", &body);
            assert!(matches!(
                process_event_at(
                    &state_mgr,
                    &monitoring_enabled,
                    &authenticator,
                    &headers,
                    &body,
                    now,
                    || {},
                ),
                Err(StatusCode::UNAUTHORIZED)
            ));
        }

        for body in [
            event_body(now, "ABCDEFABCDEFABCDEFABCDEFABCDEFAB"),
            serde_json::to_vec(&json!({
                "v": 2,
                "event": "Stop",
                "source_id": null,
                "turn_id": null,
                "sent_at": now,
                "nonce": "00000000000000000000000000000004",
                "unexpected": true
            }))
            .unwrap(),
        ] {
            let headers = signature_headers(&token, "POST", "/event", &body);
            assert!(matches!(
                process_event_at(
                    &state_mgr,
                    &monitoring_enabled,
                    &authenticator,
                    &headers,
                    &body,
                    now,
                    || {},
                ),
                Err(StatusCode::UNAUTHORIZED)
            ));
        }
        assert!(state_mgr.state.lock().unwrap().current_session.is_none());

        let body = event_body(now, "00000000000000000000000000000005");
        let headers = signature_headers(&token, "POST", "/event", &body);
        assert!(process_event_at(
            &state_mgr,
            &monitoring_enabled,
            &authenticator,
            &headers,
            &body,
            now,
            || {},
        )
        .unwrap()
        .is_some());
        assert!(matches!(
            process_event_at(
                &state_mgr,
                &monitoring_enabled,
                &authenticator,
                &headers,
                &body,
                now,
                || {},
            ),
            Err(StatusCode::UNAUTHORIZED)
        ));
        assert_eq!(
            state_mgr
                .state
                .lock()
                .unwrap()
                .current_session
                .as_ref()
                .unwrap()
                .interaction_count,
            1
        );
    }

    #[test]
    fn concurrent_replay_consumes_a_nonce_exactly_once() {
        let now = 1_700_000_000;
        let token = test_auth_token();
        let authenticator = Arc::new(RequestAuthenticator::new(token.clone()));
        let body = Arc::new(event_body(now, "00000000000000000000000000000006"));
        let headers = Arc::new(signature_headers(&token, "POST", "/event", &body));
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let mut workers = Vec::new();
        for _ in 0..8 {
            let authenticator = authenticator.clone();
            let body = body.clone();
            let headers = headers.clone();
            let barrier = barrier.clone();
            workers.push(std::thread::spawn(move || {
                barrier.wait();
                authenticate_event_request_at(&authenticator, &headers, &body, now).is_ok()
            }));
        }
        assert_eq!(
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .filter(|accepted| *accepted)
                .count(),
            1
        );
    }

    #[test]
    fn status_uses_versioned_short_lived_hmac_and_one_time_nonce() {
        let now = 1_700_000_000;
        let token = test_auth_token();
        let authenticator = RequestAuthenticator::new(token.clone());
        let headers = status_headers(&token, now, "00000000000000000000000000000007");
        assert!(verify_status_request_at(&authenticator, &headers, now));
        assert!(!verify_status_request_at(&authenticator, &headers, now));

        let expired = status_headers(
            &token,
            now - AUTH_MAX_AGE_SECONDS - 1,
            "00000000000000000000000000000008",
        );
        assert!(!verify_status_request_at(&authenticator, &expired, now));

        let mut duplicate = status_headers(&token, now, "00000000000000000000000000000009");
        duplicate.append(
            NONCE_HEADER_NAME,
            "00000000000000000000000000000009".parse().unwrap(),
        );
        assert!(!verify_status_request_at(&authenticator, &duplicate, now));
    }
}
