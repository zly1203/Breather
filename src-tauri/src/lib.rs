mod codex_connection;
mod codex_install;
mod controls;
mod diagnostics;
// Retain the legacy Claude adapter and its migration tests. The Codex-first
// desktop entrypoints do not call it; shared authenticated-file I/O still does.
#[allow(dead_code)]
mod hook_install;
mod messages;
mod rules;
mod server;
mod state;
#[cfg(target_os = "macos")]
mod updates;

use diagnostics::{DiagnosticCommandError, DiagnosticEvent, DiagnosticExport, Diagnostics};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{
    menu::{Menu, MenuItem},
    Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder,
};

use state::{MonitoringPreference, SaveStatus, SessionSummary, StateManager};

const WINDOW_LABEL: &str = "main";
const WINDOW_WIDTH: f64 = 320.0;
const WINDOW_HEIGHT: f64 = 420.0;

/// Debounce guard: timestamp (ms) of the last toggle.
/// Prevents double-toggle from press+release firing two Click events.
static LAST_TOGGLE_MS: AtomicI64 = AtomicI64::new(0);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum HookSetupStatus {
    #[default]
    Checking,
    ReviewRequired,
    Ready,
    CodexNotFound,
    Disconnected,
    DisconnectError,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum HistoryHealth {
    Ready,
    WritePending,
    Protected,
}

#[derive(Default)]
struct MonitoringStatus {
    hook_setup: Mutex<HookSetupStatus>,
    lifecycle: tokio::sync::Mutex<()>,
}

impl MonitoringStatus {
    fn hook_setup(&self) -> HookSetupStatus {
        *self.hook_setup.lock().unwrap()
    }

    fn set_hook_setup(&self, status: HookSetupStatus) {
        *self.hook_setup.lock().unwrap() = status;
    }

    fn begin_hook_setup(&self) -> Result<(), &'static str> {
        let mut hook_setup = self.hook_setup.lock().unwrap();
        if *hook_setup == HookSetupStatus::Checking {
            return Err("Monitoring setup is already in progress.");
        }
        *hook_setup = HookSetupStatus::Checking;
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
struct MonitoringStatusResponse {
    provider: state::MonitoringProvider,
    setup: HookSetupStatus,
    tracking: bool,
    enabled: bool,
    configured: bool,
    app_version: &'static str,
    last_signal_at: Option<i64>,
    history: HistoryHealth,
}

fn hook_setup_status(outcome: &codex_install::InstallOutcome) -> HookSetupStatus {
    match outcome {
        codex_install::InstallOutcome::Installed
        | codex_install::InstallOutcome::AlreadyInstalled => HookSetupStatus::ReviewRequired,
        codex_install::InstallOutcome::CodexNotFound => HookSetupStatus::CodexNotFound,
        codex_install::InstallOutcome::Error(_) => HookSetupStatus::Error,
    }
}

/// A written configuration is not proof that Codex has trusted or run a hook.
/// Require an authenticated Submit and Stop for the same turn in this run.
fn observed_setup_status(setup: HookSetupStatus, verified: bool) -> HookSetupStatus {
    if setup == HookSetupStatus::ReviewRequired && verified {
        HookSetupStatus::Ready
    } else {
        setup
    }
}

fn is_tracking(state: &state::AppState) -> bool {
    state
        .current_session
        .as_ref()
        .is_some_and(|session| !session.in_flight.is_empty())
}

fn should_send_session_summary(preference: MonitoringPreference, summary: &SessionSummary) -> bool {
    preference.enabled
        && !preference.disconnected
        && summary.duration_minutes >= 5
        && summary.interaction_count >= 5
}

fn should_reconcile_codex_hooks(is_primary_instance: bool) -> bool {
    is_primary_instance
}

fn ensure_monitoring_can_start(setup: HookSetupStatus) -> Result<(), &'static str> {
    if setup != HookSetupStatus::Ready {
        return Err("Monitoring can only start after Codex setup is ready.");
    }
    Ok(())
}

fn ensure_codex_can_reconnect(
    disconnected: bool,
    setup: HookSetupStatus,
) -> Result<(), &'static str> {
    if !disconnected {
        return Err("Codex is not currently disconnected.");
    }
    match setup {
        HookSetupStatus::Disconnected => Ok(()),
        HookSetupStatus::DisconnectError => {
            Err("Finish the pending Codex disconnect before reconnecting.")
        }
        _ => Err("Codex can only be reconnected after a completed disconnect."),
    }
}

fn history_health(health: state::PersistenceHealth) -> HistoryHealth {
    if !health.enabled {
        HistoryHealth::Protected
    } else if health.recent_failure {
        HistoryHealth::WritePending
    } else {
        HistoryHealth::Ready
    }
}

const MONITORING_PERSISTENCE_UNAVAILABLE: &str =
    "Monitoring could not be changed while local history is protected.";
const MONITORING_WRITE_PENDING: &str =
    "Monitoring could not be changed because the setting was not saved safely.";
const PREVIOUS_MONITORING_SETTING_ACTIVE: &str =
    "Your previous monitoring setting is still active. Check that your disk has free space, then try again.";
const MONITORING_PAUSED_FOR_RUN: &str =
    "Monitoring is paused for this run, but Breather could not save that preference. Keep Breather open and check that your disk has free space.";

fn monitoring_save_result(
    result: Result<SaveStatus, state::SaveError>,
    app_handle: &tauri::AppHandle,
    write_failure_message: &'static str,
) -> Result<(), String> {
    match result {
        Ok(SaveStatus::Saved | SaveStatus::Unchanged) => Ok(()),
        Ok(SaveStatus::Disabled) => Err(MONITORING_PERSISTENCE_UNAVAILABLE.to_owned()),
        Err(error) => {
            if error.should_notify_user() {
                server::send_notification(
                    app_handle,
                    "Breather couldn't save this change",
                    write_failure_message,
                );
            }
            Err(MONITORING_WRITE_PENDING.to_owned())
        }
    }
}

fn retry_setup_result(outcome: &codex_install::InstallOutcome) -> Result<(), String> {
    match outcome {
        codex_install::InstallOutcome::Installed
        | codex_install::InstallOutcome::AlreadyInstalled => Ok(()),
        codex_install::InstallOutcome::CodexNotFound => {
            Err("Codex was not found. Install it, then try again.".into())
        }
        codex_install::InstallOutcome::Error(error) => {
            Err(format!("Monitoring setup failed: {error}"))
        }
    }
}

#[tauri::command]
fn get_session_stats(state_mgr: tauri::State<'_, Arc<StateManager>>) -> serde_json::Value {
    let character = rules::character_state(&state_mgr);
    match state_mgr.get_stats() {
        Some(stats) => {
            let mut v = serde_json::to_value(stats).unwrap_or_default();
            v["character"] = serde_json::json!(character);
            v
        }
        None => serde_json::json!({"active": false, "character": character}),
    }
}

#[tauri::command]
fn set_intensity(
    app_handle: tauri::AppHandle,
    state_mgr: tauri::State<'_, Arc<StateManager>>,
    level: u8,
) -> Result<(), String> {
    server::set_intensity_or_notify(&state_mgr, &app_handle, level)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn get_intensity(state_mgr: tauri::State<'_, Arc<StateManager>>) -> u8 {
    state_mgr.state.lock().unwrap().intensity
}

#[tauri::command]
fn get_today_total(state_mgr: tauri::State<'_, Arc<StateManager>>) -> u32 {
    state_mgr.get_today_total()
}

#[tauri::command]
fn get_monitoring_status(
    state_mgr: tauri::State<'_, Arc<StateManager>>,
    monitoring_status: tauri::State<'_, Arc<MonitoringStatus>>,
) -> MonitoringStatusResponse {
    let signal_at = state_mgr.codex_signal_at();
    let setup = observed_setup_status(
        monitoring_status.hook_setup(),
        state_mgr.codex_connection_verified(),
    );
    let tracking = is_tracking(&state_mgr.state.lock().unwrap());
    let preference = state_mgr.monitoring_preference();
    MonitoringStatusResponse {
        provider: preference.provider,
        setup,
        tracking,
        enabled: preference.enabled && !preference.disconnected,
        configured: preference.configured,
        app_version: env!("BREATHER_BUILD_VERSION"),
        last_signal_at: signal_at,
        history: history_health(state_mgr.persistence_health()),
    }
}

#[tauri::command]
async fn enable_monitoring(
    app_handle: tauri::AppHandle,
    state_mgr: tauri::State<'_, Arc<StateManager>>,
    monitoring_status: tauri::State<'_, Arc<MonitoringStatus>>,
    monitoring_enabled: tauri::State<'_, Arc<AtomicBool>>,
    diagnostics: tauri::State<'_, Arc<Diagnostics>>,
) -> Result<(), String> {
    let _lifecycle = monitoring_status.lifecycle.lock().await;
    ensure_monitoring_can_start(observed_setup_status(
        monitoring_status.hook_setup(),
        state_mgr.codex_connection_verified(),
    ))
    .map_err(str::to_owned)?;
    monitoring_save_result(
        state_mgr.set_monitoring_enabled_and_save(true),
        &app_handle,
        PREVIOUS_MONITORING_SETTING_ACTIVE,
    )?;
    monitoring_enabled.store(true, Ordering::Release);
    diagnostics.record(DiagnosticEvent::MonitoringEnabled);
    app_handle.emit("monitoring-status-updated", ()).ok();
    Ok(())
}

#[tauri::command]
async fn disable_monitoring(
    app_handle: tauri::AppHandle,
    state_mgr: tauri::State<'_, Arc<StateManager>>,
    monitoring_status: tauri::State<'_, Arc<MonitoringStatus>>,
    monitoring_enabled: tauri::State<'_, Arc<AtomicBool>>,
    diagnostics: tauri::State<'_, Arc<Diagnostics>>,
) -> Result<(), String> {
    let _lifecycle = monitoring_status.lifecycle.lock().await;
    // Stop new HTTP work before waiting on the state transaction. The state
    // layer also checks the durable flag under its own mutex, closing the
    // narrow race for requests that observed the previous atomic value.
    monitoring_enabled.store(false, Ordering::Release);
    if let Err(error) = monitoring_save_result(
        state_mgr.set_monitoring_enabled_and_save(false),
        &app_handle,
        MONITORING_PAUSED_FOR_RUN,
    ) {
        diagnostics.record(DiagnosticEvent::MonitoringPaused);
        app_handle.emit("monitoring-status-updated", ()).ok();
        app_handle.emit("session-updated", ()).ok();
        return Err(error);
    }
    diagnostics.record(DiagnosticEvent::MonitoringPaused);
    app_handle.emit("monitoring-status-updated", ()).ok();
    app_handle.emit("session-updated", ()).ok();
    Ok(())
}

#[tauri::command]
fn show_onboarding_window(app_handle: tauri::AppHandle) {
    show_main_window(&app_handle);
}

#[tauri::command]
async fn retry_monitoring_setup(
    app_handle: tauri::AppHandle,
    state_mgr: tauri::State<'_, Arc<StateManager>>,
    monitoring_status: tauri::State<'_, Arc<MonitoringStatus>>,
    diagnostics: tauri::State<'_, Arc<Diagnostics>>,
) -> Result<(), String> {
    let _lifecycle = monitoring_status.lifecycle.lock().await;
    if !state_mgr.persistence_health().enabled {
        return Err(MONITORING_PERSISTENCE_UNAVAILABLE.to_owned());
    }
    let monitoring_status = monitoring_status.inner().clone();
    monitoring_status
        .begin_hook_setup()
        .map_err(str::to_owned)?;
    state_mgr.reset_codex_signal();
    app_handle.emit("monitoring-status-updated", ()).ok();

    if state_mgr.monitoring_preference().disconnected {
        let outcome = tokio::task::spawn_blocking(codex_install::disconnect_codex)
            .await
            .unwrap_or(codex_install::DisconnectOutcome::Error(
                "join failed".into(),
            ));
        let result = match outcome {
            codex_install::DisconnectOutcome::Disconnected
            | codex_install::DisconnectOutcome::AlreadyDisconnected
            | codex_install::DisconnectOutcome::CodexNotFound => {
                diagnostics.record(DiagnosticEvent::CodexDisconnected);
                monitoring_status.set_hook_setup(HookSetupStatus::Disconnected);
                Ok(())
            }
            codex_install::DisconnectOutcome::Error(_) => {
                diagnostics.record(DiagnosticEvent::HookSetupFailed);
                monitoring_status.set_hook_setup(HookSetupStatus::DisconnectError);
                Err(DISCONNECT_FAILED.to_owned())
            }
        };
        app_handle.emit("monitoring-status-updated", ()).ok();
        return result;
    }

    let outcome = tokio::task::spawn_blocking(codex_install::ensure_hook_installed)
        .await
        .unwrap_or(codex_install::InstallOutcome::Error("join failed".into()));
    diagnostics.record(diagnostic_hook_setup_event(&outcome));
    let mut setup = hook_setup_status(&outcome);
    let mut result = retry_setup_result(&outcome);
    if result.is_ok() {
        if let Err(error) = monitoring_save_result(
            state_mgr.set_codex_disconnected_and_save(false),
            &app_handle,
            PREVIOUS_MONITORING_SETTING_ACTIVE,
        ) {
            setup = HookSetupStatus::Error;
            result = Err(error);
        }
    }
    monitoring_status.set_hook_setup(setup);
    app_handle.emit("monitoring-status-updated", ()).ok();

    result
}

const DISCONNECT_FAILED: &str =
    "Codex could not be disconnected safely. Your settings were not guessed or overwritten.";
const RECONNECT_FAILED: &str = "Codex could not be reconnected safely. Monitoring remains paused.";

#[tauri::command]
async fn reconnect_codex(
    app_handle: tauri::AppHandle,
    state_mgr: tauri::State<'_, Arc<StateManager>>,
    monitoring_status: tauri::State<'_, Arc<MonitoringStatus>>,
    diagnostics: tauri::State<'_, Arc<Diagnostics>>,
) -> Result<(), String> {
    let _lifecycle = monitoring_status.lifecycle.lock().await;
    if !state_mgr.persistence_health().enabled {
        return Err(MONITORING_PERSISTENCE_UNAVAILABLE.to_owned());
    }
    let preference = state_mgr.monitoring_preference();
    ensure_codex_can_reconnect(preference.disconnected, monitoring_status.hook_setup())
        .map_err(str::to_owned)?;
    monitoring_status
        .begin_hook_setup()
        .map_err(str::to_owned)?;
    state_mgr.reset_codex_signal();
    app_handle.emit("monitoring-status-updated", ()).ok();

    let outcome = tokio::task::spawn_blocking(codex_install::ensure_hook_installed)
        .await
        .unwrap_or(codex_install::InstallOutcome::Error("join failed".into()));
    diagnostics.record(diagnostic_hook_setup_event(&outcome));

    if retry_setup_result(&outcome).is_err() {
        // The durable disconnect preference remains authoritative. Keep the
        // UI on Reconnect instead of routing a failed reconnect through the
        // ordinary setup repair path, which intentionally removes hooks while
        // disconnected.
        monitoring_status.set_hook_setup(HookSetupStatus::Disconnected);
        app_handle.emit("monitoring-status-updated", ()).ok();
        return match outcome {
            codex_install::InstallOutcome::CodexNotFound => {
                Err("Codex was not found. Install it, then reconnect.".into())
            }
            _ => Err(RECONNECT_FAILED.to_owned()),
        };
    }

    if monitoring_save_result(
        state_mgr.set_codex_disconnected_and_save(false),
        &app_handle,
        PREVIOUS_MONITORING_SETTING_ACTIVE,
    )
    .is_err()
    {
        diagnostics.record(DiagnosticEvent::HookSetupFailed);
        // Installing the hook precedes the durable preference update so a
        // crash can always reconcile from `disconnected = true`. If that
        // update cannot be saved, remove the just-installed hook again before
        // returning whenever it is safe to do so.
        let rollback = tokio::task::spawn_blocking(codex_install::disconnect_codex)
            .await
            .unwrap_or(codex_install::DisconnectOutcome::Error(
                "join failed".into(),
            ));
        match rollback {
            codex_install::DisconnectOutcome::Disconnected
            | codex_install::DisconnectOutcome::AlreadyDisconnected
            | codex_install::DisconnectOutcome::CodexNotFound => {
                monitoring_status.set_hook_setup(HookSetupStatus::Disconnected);
            }
            codex_install::DisconnectOutcome::Error(_) => {
                diagnostics.record(DiagnosticEvent::HookSetupFailed);
                monitoring_status.set_hook_setup(HookSetupStatus::DisconnectError);
            }
        }
        app_handle.emit("monitoring-status-updated", ()).ok();
        return Err(RECONNECT_FAILED.to_owned());
    }

    // Clearing the disconnect preference deliberately does not enable
    // monitoring. The next explicit user action is Resume monitoring.
    monitoring_status.set_hook_setup(HookSetupStatus::ReviewRequired);
    app_handle.emit("monitoring-status-updated", ()).ok();
    Ok(())
}

#[tauri::command]
async fn disconnect_codex(
    app_handle: tauri::AppHandle,
    state_mgr: tauri::State<'_, Arc<StateManager>>,
    monitoring_status: tauri::State<'_, Arc<MonitoringStatus>>,
    monitoring_enabled: tauri::State<'_, Arc<AtomicBool>>,
    diagnostics: tauri::State<'_, Arc<Diagnostics>>,
) -> Result<(), String> {
    let _lifecycle = monitoring_status.lifecycle.lock().await;
    if !state_mgr.persistence_health().enabled {
        return Err(MONITORING_PERSISTENCE_UNAVAILABLE.to_owned());
    }
    let previous_setup = monitoring_status.hook_setup();
    monitoring_status
        .begin_hook_setup()
        .map_err(str::to_owned)?;
    app_handle.emit("monitoring-status-updated", ()).ok();

    monitoring_enabled.store(false, Ordering::Release);
    state_mgr.reset_codex_signal();
    if let Err(error) = monitoring_save_result(
        state_mgr.set_codex_disconnected_and_save(true),
        &app_handle,
        MONITORING_PAUSED_FOR_RUN,
    ) {
        monitoring_status.set_hook_setup(previous_setup);
        diagnostics.record(DiagnosticEvent::MonitoringPaused);
        app_handle.emit("monitoring-status-updated", ()).ok();
        app_handle.emit("session-updated", ()).ok();
        return Err(error);
    }

    let outcome = tokio::task::spawn_blocking(codex_install::disconnect_codex)
        .await
        .unwrap_or(codex_install::DisconnectOutcome::Error(
            "join failed".into(),
        ));
    match outcome {
        codex_install::DisconnectOutcome::Disconnected
        | codex_install::DisconnectOutcome::AlreadyDisconnected
        | codex_install::DisconnectOutcome::CodexNotFound => {
            diagnostics.record(DiagnosticEvent::CodexDisconnected);
            monitoring_status.set_hook_setup(HookSetupStatus::Disconnected);
            app_handle.emit("monitoring-status-updated", ()).ok();
            app_handle.emit("session-updated", ()).ok();
            Ok(())
        }
        codex_install::DisconnectOutcome::Error(_) => {
            diagnostics.record(DiagnosticEvent::HookSetupFailed);
            monitoring_status.set_hook_setup(HookSetupStatus::DisconnectError);
            app_handle.emit("monitoring-status-updated", ()).ok();
            server::send_notification(
                &app_handle,
                "Codex disconnect needs attention",
                "Monitoring is paused, but Breather left Codex settings unchanged because it could not remove the hooks safely.",
            );
            Err(DISCONNECT_FAILED.to_owned())
        }
    }
}

fn diagnostic_hook_setup_event(outcome: &codex_install::InstallOutcome) -> DiagnosticEvent {
    match outcome {
        codex_install::InstallOutcome::Installed
        | codex_install::InstallOutcome::AlreadyInstalled => DiagnosticEvent::HookReviewRequired,
        codex_install::InstallOutcome::CodexNotFound => DiagnosticEvent::HookSetupCodexUnavailable,
        codex_install::InstallOutcome::Error(_) => DiagnosticEvent::HookSetupFailed,
    }
}

#[tauri::command]
fn get_diagnostics_snapshot(
    diagnostics: tauri::State<'_, Arc<Diagnostics>>,
) -> Result<DiagnosticExport, DiagnosticCommandError> {
    diagnostics.preview()
}

#[tauri::command]
fn export_diagnostics(
    diagnostics: tauri::State<'_, Arc<Diagnostics>>,
    destination_path: String,
) -> Result<DiagnosticExport, DiagnosticCommandError> {
    diagnostics.export_to(Path::new(&destination_path))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Establish process ownership before reading persistent state. A second
    // app instance cannot bind this listener, so it stays read/write-disabled
    // and cannot overwrite the running instance's newer state on exit.
    let server_listener = server::bind_listener();
    let is_primary_instance = server_listener.is_ok();
    let state_mgr = Arc::new(StateManager::new());
    let monitoring_status = Arc::new(MonitoringStatus::default());
    let state_persistence_failed = server_listener.is_ok() && !state_mgr.activate_persistence();
    // This development build is Codex-first. Switching an older Claude
    // history to Codex requires a new explicit Start; no Claude files or
    // processes are inspected or modified, including at startup.
    if is_primary_instance {
        let _ = state_mgr.activate_codex_and_save();
    }
    let monitoring_preference = state_mgr.monitoring_preference();
    let monitoring_enabled = Arc::new(AtomicBool::new(
        monitoring_preference.enabled && !monitoring_preference.disconnected,
    ));

    // Free-form application errors can contain user paths. Keep them out of
    // persistent files; the typed diagnostics store below is the only release
    // channel that writes support data to disk.
    let log_builder = tauri_plugin_log::Builder::default().clear_targets();
    #[cfg(debug_assertions)]
    let log_builder = log_builder
        .target(tauri_plugin_log::Target::new(
            tauri_plugin_log::TargetKind::Stdout,
        ))
        .level(log::LevelFilter::Info);
    #[cfg(not(debug_assertions))]
    let log_builder = log_builder.level(log::LevelFilter::Off);

    tauri::Builder::default()
        .plugin(log_builder.build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .manage(state_mgr.clone())
        .manage(monitoring_status.clone())
        .manage(monitoring_enabled.clone())
        .invoke_handler(tauri::generate_handler![
            get_session_stats,
            set_intensity,
            get_intensity,
            get_today_total,
            get_monitoring_status,
            enable_monitoring,
            disable_monitoring,
            show_onboarding_window,
            retry_monitoring_setup,
            reconnect_codex,
            disconnect_codex,
            codex_connection::open_codex_project,
            controls::get_launch_at_login,
            controls::set_launch_at_login,
            controls::test_notification,
            controls::open_feedback_page,
            controls::clear_activity,
            controls::choose_diagnostics_destination,
            get_diagnostics_snapshot,
            export_diagnostics,
        ])
        .setup(move |app| {
            let diagnostics = Arc::new(
                dirs::home_dir()
                    .map(|home| {
                        Diagnostics::initialize(
                            home.join(".breather").join("diagnostics"),
                            is_primary_instance,
                        )
                    })
                    .unwrap_or_else(Diagnostics::unavailable),
            );
            app.manage(diagnostics.clone());
            diagnostics::install_panic_hook(diagnostics.clone());
            if is_primary_instance {
                diagnostics.record(DiagnosticEvent::ServerListenerReady);
                diagnostics.record(if state_persistence_failed {
                    DiagnosticEvent::StatePersistenceUnavailable
                } else {
                    DiagnosticEvent::StatePersistenceReady
                });
                let diagnostics_for_maintenance = diagnostics.clone();
                tauri::async_runtime::spawn(async move {
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(6 * 60 * 60)).await;
                        diagnostics_for_maintenance.maintain();
                    }
                });
            }

            #[cfg(target_os = "macos")]
            {
                app.set_activation_policy(tauri::ActivationPolicy::Accessory);
                server::init_macos_notifications(&app.config().identifier);
            }

            // A listener loser must not touch Codex settings at all. Start
            // only the failure path, which reports the occupied port and exits;
            // both install and durable-disconnect reconciliation are skipped.
            if !should_reconcile_codex_hooks(is_primary_instance) {
                let mgr = state_mgr.clone();
                let monitoring_enabled_for_server = monitoring_enabled.clone();
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    server::start_server(
                        server_listener,
                        mgr,
                        monitoring_enabled_for_server,
                        handle,
                    )
                    .await;
                });
                return Ok(());
            }

            if state_persistence_failed {
                log::warn!("state persistence disabled: state could not be loaded safely");
                server::send_notification(
                    app.handle(),
                    "Breather history is protected",
                    "The existing history could not be read safely. It was not overwritten, but new history will not be saved until Breather is restarted after the file is repaired.",
                );
            }

            // Pre-create the window hidden so the first click is instant
            // (webview, HTML, CSS, fonts are all loaded before the user asks).
            create_window(&app.handle().clone(), false);

            // A deliberate Disconnect survives restart. Pause does not remove
            // the hooks, but Disconnect must never be silently undone here.
            // Reconcile an interrupted disconnect before claiming success so
            // a crash between saving intent and editing Codex settings cannot
            // leave a hidden active hook behind.
            if !state_mgr.codex_auto_setup_allowed() {
                // No trustworthy connection preference: neither install nor
                // remove hooks. Only explicit recovery may change this.
                monitoring_status.set_hook_setup(HookSetupStatus::Error);
                show_main_window(app.handle());
            } else if monitoring_preference.disconnected {
                let handle_for_disconnect = app.handle().clone();
                let monitoring_status_for_disconnect = monitoring_status.clone();
                let diagnostics_for_disconnect = diagnostics.clone();
                tauri::async_runtime::spawn(async move {
                    let outcome = tokio::task::spawn_blocking(codex_install::disconnect_codex)
                        .await
                        .unwrap_or(codex_install::DisconnectOutcome::Error(
                            "join failed".into(),
                        ));
                    match outcome {
                        codex_install::DisconnectOutcome::Disconnected
                        | codex_install::DisconnectOutcome::AlreadyDisconnected
                        | codex_install::DisconnectOutcome::CodexNotFound => {
                            monitoring_status_for_disconnect
                                .set_hook_setup(HookSetupStatus::Disconnected);
                            log::info!("Codex hooks remain disconnected by user preference");
                        }
                        codex_install::DisconnectOutcome::Error(_) => {
                            monitoring_status_for_disconnect
                                .set_hook_setup(HookSetupStatus::DisconnectError);
                            diagnostics_for_disconnect.record(DiagnosticEvent::HookSetupFailed);
                            server::send_notification(
                                &handle_for_disconnect,
                                "Codex disconnect needs attention",
                                "Monitoring remains paused, but Breather could not verify that its Codex hooks were removed safely.",
                            );
                            show_main_window(&handle_for_disconnect);
                        }
                    }
                    handle_for_disconnect
                        .emit("monitoring-status-updated", ())
                        .ok();
                });
            } else {
                // Connect to Codex: install hook.sh and register it in
                // settings.json (idempotent, safe to run every launch).
                let handle_for_hook = app.handle().clone();
                let monitoring_status_for_hook = monitoring_status.clone();
                let diagnostics_for_hook = diagnostics.clone();
                tauri::async_runtime::spawn(async move {
                    // Run on a blocking thread so file I/O doesn't stall the runtime.
                    let outcome = tokio::task::spawn_blocking(codex_install::ensure_hook_installed)
                        .await
                        .unwrap_or(codex_install::InstallOutcome::Error("join failed".into()));
                    diagnostics_for_hook.record(diagnostic_hook_setup_event(&outcome));
                    monitoring_status_for_hook.set_hook_setup(hook_setup_status(&outcome));
                    handle_for_hook.emit("monitoring-status-updated", ()).ok();
                    match outcome {
                        codex_install::InstallOutcome::Installed => {
                            server::send_notification(
                                &handle_for_hook,
                                "Finish Codex setup",
                                "In Codex, review Breather in Settings > Hooks. Send a message in a local project and wait for the reply, then return here to start.",
                            );
                            show_main_window(&handle_for_hook);
                        }
                        codex_install::InstallOutcome::CodexNotFound => {
                            log::info!("Codex not detected; hook not installed");
                            show_main_window(&handle_for_hook);
                        }
                        codex_install::InstallOutcome::AlreadyInstalled => {
                            log::info!("hook already registered");
                        }
                        codex_install::InstallOutcome::Error(_) => {
                            log::warn!("hook install failed");
                            server::send_notification(
                                &handle_for_hook,
                                "Breather setup needs attention",
                                "Your Codex settings were left unchanged because they could not be updated safely.",
                            );
                            show_main_window(&handle_for_hook);
                        }
                    }
                });
            }

            let quit = MenuItem::with_id(app, "quit", "Quit Breather", true, None::<&str>)?;
            #[cfg(target_os = "macos")]
            let check = MenuItem::with_id(app, "updates", updates::MENU_TITLE, true, None::<&str>)?;
            #[cfg(target_os = "macos")]
            let menu = Menu::with_items(app, &[&check, &quit])?;
            #[cfg(not(target_os = "macos"))]
            let menu = Menu::with_items(app, &[&quit])?;

            let tray = app.tray_by_id("main").expect("tray icon not found");
            tray.set_menu(Some(menu))?;
            tray.set_show_menu_on_left_click(false)?;

            tray.on_menu_event(move |app, event| {
                #[cfg(target_os = "macos")]
                if event.id() == check.id() {
                    updates::check(check.clone());
                    return;
                }
                if event.id.as_ref() == "quit" {
                    let mut should_exit = true;
                    if let Some(mgr) = app.try_state::<Arc<StateManager>>() {
                        mgr.close_current_session();
                        if let Err(error) = server::save_state_or_notify(&mgr, app) {
                            should_exit = !error.should_prevent_exit();
                        }
                    }
                    if should_exit {
                        app.exit(0);
                    }
                }
            });

            // Left-click: toggle window. Debounced at 400ms to absorb
            // the Down+Up pair that macOS fires for a single click.
            tray.on_tray_icon_event(|tray, event| {
                if let tauri::tray::TrayIconEvent::Click {
                    button: tauri::tray::MouseButton::Left, ..
                } = event {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as i64;
                    let prev = LAST_TOGGLE_MS.load(Ordering::Relaxed);
                    if now.saturating_sub(prev) > 400 {
                        LAST_TOGGLE_MS.store(now, Ordering::Relaxed);
                        toggle_window(tray.app_handle());
                    }
                }
            });

            // HTTP server for hook events.
            let mgr = state_mgr.clone();
            let monitoring_enabled_for_server = monitoring_enabled.clone();
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                server::start_server(
                    server_listener,
                    mgr,
                    monitoring_enabled_for_server,
                    handle,
                )
                .await;
            });

            // Background timer: check for stale sessions every 2 minutes.
            let mgr2 = state_mgr.clone();
            let handle2 = app.handle().clone();
            let monitoring_status_for_stale = monitoring_status.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(120)).await;
                    // Serialize session closure with explicit lifecycle commands;
                    // the worker also rechecks its generation at OS dispatch.
                    let _lifecycle = monitoring_status_for_stale.lifecycle.lock().await;
                    let generation = mgr2.monitoring_generation();
                    let summary = mgr2.check_and_close_stale();
                    // Retry any dirty state on every tick. StateManager avoids
                    // disk I/O when nothing has changed.
                    let _ = server::save_state_or_notify(&mgr2, &handle2);
                    if let Some(summary) = summary {
                        handle2.emit("session-updated", ()).ok();
                        if should_send_session_summary(mgr2.monitoring_preference(), &summary) {
                            let msg = format!(
                                "Session complete. {}, {} interactions. Nice work, go get some air.",
                                server::format_duration(summary.duration_minutes),
                                summary.interaction_count
                            );
                            server::send_monitoring_notification(
                                &handle2, &mgr2, generation, "Breather", &msg,
                            );
                        }
                    }
                }
            });

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Breather")
        .run(|app, event| {
            match &event {
                RunEvent::ExitRequested { api, .. } => {
                    if let Some(mgr) = app.try_state::<Arc<StateManager>>() {
                        mgr.close_current_session();
                        if let Err(error) = server::save_state_or_notify(&mgr, app) {
                            if error.should_prevent_exit() {
                                // Keep dirty state alive so the retry timer or
                                // a later explicit quit can persist it.
                                api.prevent_exit();
                            }
                        }
                    }
                }
                // This is emitted only after exit can no longer be prevented,
                // so a failed state save never clears the unclean-run marker.
                RunEvent::Exit => {
                    if let Some(diagnostics) = app.try_state::<Arc<Diagnostics>>() {
                        diagnostics.finish_cleanly();
                    }
                }
                // Fires when macOS re-activates the app (e.g. user clicks a
                // notification banner or re-launches while running). For our
                // Accessory (menubar-only) app we use this as a cue to show
                // the main window.
                RunEvent::Reopen { .. } => {
                    if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
                        window.show().ok();
                        window.set_focus().ok();
                    }
                }
                _ => {}
            }
        });
}

fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
        window.show().ok();
        window.set_focus().ok();
    }
}

fn toggle_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
        if window.is_visible().unwrap_or(false) {
            window.hide().ok();
        } else {
            window.show().ok();
            window.set_focus().ok();
        }
    } else {
        // Fallback in case the pre-created window got destroyed.
        create_window(app, true);
    }
}

fn create_window(app: &tauri::AppHandle, visible: bool) {
    if let Ok(window) =
        WebviewWindowBuilder::new(app, WINDOW_LABEL, WebviewUrl::App("index.html".into()))
            .title("Breather")
            .inner_size(WINDOW_WIDTH, WINDOW_HEIGHT)
            .resizable(false)
            .minimizable(false)
            .maximizable(false)
            .visible(visible)
            .build()
    {
        let win_handle = window.clone();
        window.on_window_event(move |event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                win_handle.hide().ok();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_setup_status_covers_every_install_outcome() {
        assert_eq!(
            hook_setup_status(&codex_install::InstallOutcome::Installed),
            HookSetupStatus::ReviewRequired
        );
        assert_eq!(
            hook_setup_status(&codex_install::InstallOutcome::AlreadyInstalled),
            HookSetupStatus::ReviewRequired
        );
        assert_eq!(
            hook_setup_status(&codex_install::InstallOutcome::CodexNotFound),
            HookSetupStatus::CodexNotFound
        );
        assert_eq!(
            hook_setup_status(&codex_install::InstallOutcome::Error("test".into())),
            HookSetupStatus::Error
        );
    }

    #[test]
    fn listener_loser_skips_every_codex_settings_reconciliation() {
        assert!(should_reconcile_codex_hooks(true));
        assert!(!should_reconcile_codex_hooks(false));
    }

    #[test]
    fn tracking_requires_an_in_flight_turn() {
        let mut state = state::AppState::default();
        assert!(!is_tracking(&state));

        state.current_session = Some(state::SessionState::default());
        assert!(!is_tracking(&state));

        state
            .current_session
            .as_mut()
            .unwrap()
            .in_flight
            .push(state::InFlightTurn::default());
        assert!(is_tracking(&state));
    }

    #[test]
    fn explicit_pause_or_disconnect_suppresses_delayed_session_summary() {
        let summary = state::SessionSummary {
            duration_minutes: 30,
            interaction_count: 20,
            ..state::SessionSummary::default()
        };
        assert!(should_send_session_summary(
            state::MonitoringPreference {
                provider: state::MonitoringProvider::Codex,
                configured: true,
                enabled: true,
                disconnected: false,
            },
            &summary,
        ));
        assert!(!should_send_session_summary(
            state::MonitoringPreference {
                provider: state::MonitoringProvider::Codex,
                configured: true,
                enabled: false,
                disconnected: false,
            },
            &summary,
        ));
        assert!(!should_send_session_summary(
            state::MonitoringPreference {
                provider: state::MonitoringProvider::Codex,
                configured: true,
                enabled: false,
                disconnected: true,
            },
            &summary,
        ));
    }

    #[test]
    fn monitoring_status_json_contract_is_stable() {
        let value = serde_json::to_value(MonitoringStatusResponse {
            provider: state::MonitoringProvider::Codex,
            setup: HookSetupStatus::Ready,
            tracking: true,
            enabled: true,
            configured: true,
            app_version: "0.2.0-test",
            last_signal_at: Some(1234),
            history: HistoryHealth::Ready,
        })
        .unwrap();

        assert_eq!(
            value,
            serde_json::json!({
                "provider": "codex",
                "setup": "ready",
                "tracking": true,
                "enabled": true,
                "configured": true,
                "app_version": "0.2.0-test",
                "last_signal_at": 1234,
                "history": "ready"
            })
        );
    }

    #[test]
    fn monitoring_can_only_be_enabled_when_setup_is_ready() {
        for setup in [
            HookSetupStatus::Checking,
            HookSetupStatus::ReviewRequired,
            HookSetupStatus::CodexNotFound,
            HookSetupStatus::Disconnected,
            HookSetupStatus::DisconnectError,
            HookSetupStatus::Error,
        ] {
            assert!(ensure_monitoring_can_start(setup).is_err());
        }

        assert!(ensure_monitoring_can_start(HookSetupStatus::Ready).is_ok());
    }

    #[test]
    fn reconnect_requires_durable_and_fully_completed_disconnect() {
        assert!(ensure_codex_can_reconnect(true, HookSetupStatus::Disconnected).is_ok());

        assert!(ensure_codex_can_reconnect(false, HookSetupStatus::Disconnected).is_err());
        for setup in [
            HookSetupStatus::Checking,
            HookSetupStatus::ReviewRequired,
            HookSetupStatus::Ready,
            HookSetupStatus::CodexNotFound,
            HookSetupStatus::DisconnectError,
            HookSetupStatus::Error,
        ] {
            assert!(ensure_codex_can_reconnect(true, setup).is_err());
        }
    }

    #[test]
    fn history_health_prefers_protection_then_pending_writes() {
        assert_eq!(
            history_health(state::PersistenceHealth {
                enabled: false,
                write_pending: true,
                recent_failure: true,
            }),
            HistoryHealth::Protected
        );
        assert_eq!(
            history_health(state::PersistenceHealth {
                enabled: true,
                write_pending: true,
                recent_failure: true,
            }),
            HistoryHealth::WritePending
        );
        // Ordinary dirty state exists briefly between an event and its save;
        // it is not a failure and should not alarm the support UI.
        assert_eq!(
            history_health(state::PersistenceHealth {
                enabled: true,
                write_pending: true,
                recent_failure: false,
            }),
            HistoryHealth::Ready
        );
        assert_eq!(
            history_health(state::PersistenceHealth {
                enabled: true,
                write_pending: false,
                recent_failure: false,
            }),
            HistoryHealth::Ready
        );
    }

    #[test]
    fn retry_result_maps_every_install_outcome() {
        assert!(retry_setup_result(&codex_install::InstallOutcome::Installed).is_ok());
        assert!(retry_setup_result(&codex_install::InstallOutcome::AlreadyInstalled).is_ok());
        assert!(retry_setup_result(&codex_install::InstallOutcome::CodexNotFound).is_err());
        assert!(retry_setup_result(&codex_install::InstallOutcome::Error("test".into())).is_err());
    }

    #[test]
    fn a_second_setup_attempt_is_rejected_while_one_is_running() {
        let status = MonitoringStatus::default();
        assert!(status.begin_hook_setup().is_err());

        status.set_hook_setup(HookSetupStatus::Error);
        assert!(status.begin_hook_setup().is_ok());
        assert_eq!(status.hook_setup(), HookSetupStatus::Checking);
        assert!(status.begin_hook_setup().is_err());
    }

    #[test]
    fn codex_setup_requires_verified_turn_and_never_overrides_errors() {
        assert_eq!(
            observed_setup_status(HookSetupStatus::ReviewRequired, false),
            HookSetupStatus::ReviewRequired
        );
        assert_eq!(
            observed_setup_status(HookSetupStatus::ReviewRequired, true),
            HookSetupStatus::Ready
        );
        for setup in [
            HookSetupStatus::Checking,
            HookSetupStatus::Error,
            HookSetupStatus::Disconnected,
            HookSetupStatus::DisconnectError,
            HookSetupStatus::CodexNotFound,
        ] {
            assert_eq!(observed_setup_status(setup, true), setup);
        }
    }

    #[test]
    fn desktop_entrypoints_never_call_the_legacy_claude_installer() {
        let production = include_str!("lib.rs").split("#[cfg(test)]").next().unwrap();
        assert!(!production.contains("hook_install::"));
        assert!(!production.contains("disconnect_claude"));
        assert!(!production.contains("reconnect_claude"));
        assert!(production.contains("codex_install::ensure_hook_installed"));
    }
}
