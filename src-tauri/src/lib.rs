mod hook_install;
mod messages;
mod rules;
mod server;
mod state;

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{
    menu::{Menu, MenuItem},
    Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder,
};

use state::StateManager;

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
    Ready,
    ClaudeNotFound,
    Error,
}

#[derive(Default)]
struct MonitoringStatus {
    hook_setup: Mutex<HookSetupStatus>,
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
    setup: HookSetupStatus,
    tracking: bool,
    enabled: bool,
}

fn hook_setup_status(outcome: &hook_install::InstallOutcome) -> HookSetupStatus {
    match outcome {
        hook_install::InstallOutcome::Installed
        | hook_install::InstallOutcome::AlreadyInstalled => HookSetupStatus::Ready,
        hook_install::InstallOutcome::ClaudeNotFound => HookSetupStatus::ClaudeNotFound,
        hook_install::InstallOutcome::Error(_) => HookSetupStatus::Error,
    }
}

fn is_tracking(state: &state::AppState) -> bool {
    state
        .current_session
        .as_ref()
        .is_some_and(|session| !session.in_flight.is_empty())
}

fn try_enable_monitoring(
    setup: HookSetupStatus,
    monitoring_enabled: &AtomicBool,
) -> Result<(), &'static str> {
    if setup != HookSetupStatus::Ready {
        return Err("Monitoring can only start after Claude Code setup is ready.");
    }
    monitoring_enabled.store(true, Ordering::Release);
    Ok(())
}

fn retry_setup_result(outcome: &hook_install::InstallOutcome) -> Result<(), String> {
    match outcome {
        hook_install::InstallOutcome::Installed
        | hook_install::InstallOutcome::AlreadyInstalled => Ok(()),
        hook_install::InstallOutcome::ClaudeNotFound => {
            Err("Claude Code was not found. Install it, then try again.".into())
        }
        hook_install::InstallOutcome::Error(error) => {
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
    monitoring_enabled: tauri::State<'_, Arc<AtomicBool>>,
) -> MonitoringStatusResponse {
    let setup = monitoring_status.hook_setup();
    let tracking = is_tracking(&state_mgr.state.lock().unwrap());
    let enabled = monitoring_enabled.load(Ordering::Acquire);
    MonitoringStatusResponse {
        setup,
        tracking,
        enabled,
    }
}

#[tauri::command]
fn enable_monitoring(
    app_handle: tauri::AppHandle,
    monitoring_status: tauri::State<'_, Arc<MonitoringStatus>>,
    monitoring_enabled: tauri::State<'_, Arc<AtomicBool>>,
) -> Result<(), String> {
    try_enable_monitoring(
        monitoring_status.hook_setup(),
        monitoring_enabled.inner().as_ref(),
    )
    .map_err(str::to_owned)?;
    app_handle.emit("monitoring-status-updated", ()).ok();
    Ok(())
}

#[tauri::command]
fn show_onboarding_window(app_handle: tauri::AppHandle) {
    show_main_window(&app_handle);
}

#[tauri::command]
async fn retry_monitoring_setup(
    app_handle: tauri::AppHandle,
    monitoring_status: tauri::State<'_, Arc<MonitoringStatus>>,
) -> Result<(), String> {
    let monitoring_status = monitoring_status.inner().clone();
    monitoring_status
        .begin_hook_setup()
        .map_err(str::to_owned)?;
    app_handle.emit("monitoring-status-updated", ()).ok();

    let outcome = tokio::task::spawn_blocking(hook_install::ensure_hook_installed)
        .await
        .unwrap_or(hook_install::InstallOutcome::Error("join failed".into()));
    monitoring_status.set_hook_setup(hook_setup_status(&outcome));
    app_handle.emit("monitoring-status-updated", ()).ok();

    retry_setup_result(&outcome)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Establish process ownership before reading persistent state. A second
    // app instance cannot bind this listener, so it stays read/write-disabled
    // and cannot overwrite the running instance's newer state on exit.
    let server_listener = server::bind_listener();
    let state_mgr = Arc::new(StateManager::new());
    let monitoring_status = Arc::new(MonitoringStatus::default());
    let monitoring_enabled = Arc::new(AtomicBool::new(false));
    let state_persistence_failed = server_listener.is_ok() && !state_mgr.activate_persistence();

    tauri::Builder::default()
        .plugin(tauri_plugin_log::Builder::default()
            .level(log::LevelFilter::Info)
            .build())
        .plugin(tauri_plugin_notification::init())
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
            show_onboarding_window,
            retry_monitoring_setup,
        ])
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            {
                app.set_activation_policy(tauri::ActivationPolicy::Accessory);
                server::init_macos_notifications(&app.config().identifier);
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

            // Connect to Claude Code: install hook.sh and register it in
            // settings.json (idempotent, safe to run every launch).
            let handle_for_hook = app.handle().clone();
            let monitoring_status_for_hook = monitoring_status.clone();
            tauri::async_runtime::spawn(async move {
                // Run on a blocking thread so file I/O doesn't stall the runtime.
                let outcome = tokio::task::spawn_blocking(hook_install::ensure_hook_installed)
                    .await
                    .unwrap_or(hook_install::InstallOutcome::Error("join failed".into()));
                monitoring_status_for_hook.set_hook_setup(hook_setup_status(&outcome));
                handle_for_hook.emit("monitoring-status-updated", ()).ok();
                match outcome {
                    hook_install::InstallOutcome::Installed => {
                        server::send_notification(
                            &handle_for_hook,
                            "Breather setup is ready",
                            "Choose your reminder level, then click Start monitoring.",
                        );
                        show_main_window(&handle_for_hook);
                    }
                    hook_install::InstallOutcome::ClaudeNotFound => {
                        log::info!("Claude Code not detected; hook not installed");
                        show_main_window(&handle_for_hook);
                    }
                    hook_install::InstallOutcome::AlreadyInstalled => {
                        log::info!("hook already registered");
                    }
                    hook_install::InstallOutcome::Error(e) => {
                        log::warn!("hook install failed: {}", e);
                        server::send_notification(
                            &handle_for_hook,
                            "Breather setup needs attention",
                            "Your Claude Code settings were left unchanged because they could not be updated safely.",
                        );
                        show_main_window(&handle_for_hook);
                    }
                }
            });

            // Right-click menu: just Quit.
            let quit = MenuItem::with_id(app, "quit", "Quit Breather", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&quit])?;

            let tray = app.tray_by_id("main").expect("tray icon not found");
            tray.set_menu(Some(menu))?;
            tray.set_show_menu_on_left_click(false)?;

            tray.on_menu_event(|app, event| {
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
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(120)).await;
                    let summary = mgr2.check_and_close_stale();
                    // Retry any dirty state on every tick. StateManager avoids
                    // disk I/O when nothing has changed.
                    let _ = server::save_state_or_notify(&mgr2, &handle2);
                    if let Some(summary) = summary {
                        handle2.emit("session-updated", ()).ok();
                        if summary.duration_minutes >= 5 && summary.interaction_count >= 5 {
                            let msg = format!(
                                "Session complete. {}, {} interactions. Nice work, go get some air.",
                                server::format_duration(summary.duration_minutes),
                                summary.interaction_count
                            );
                            server::send_notification(&handle2, "Breather", &msg);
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
            hook_setup_status(&hook_install::InstallOutcome::Installed),
            HookSetupStatus::Ready
        );
        assert_eq!(
            hook_setup_status(&hook_install::InstallOutcome::AlreadyInstalled),
            HookSetupStatus::Ready
        );
        assert_eq!(
            hook_setup_status(&hook_install::InstallOutcome::ClaudeNotFound),
            HookSetupStatus::ClaudeNotFound
        );
        assert_eq!(
            hook_setup_status(&hook_install::InstallOutcome::Error("test".into())),
            HookSetupStatus::Error
        );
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
    fn monitoring_status_json_contract_is_stable() {
        let value = serde_json::to_value(MonitoringStatusResponse {
            setup: HookSetupStatus::Ready,
            tracking: true,
            enabled: true,
        })
        .unwrap();

        assert_eq!(
            value,
            serde_json::json!({"setup": "ready", "tracking": true, "enabled": true})
        );
    }

    #[test]
    fn monitoring_can_only_be_enabled_when_setup_is_ready() {
        let enabled = AtomicBool::new(false);

        for setup in [
            HookSetupStatus::Checking,
            HookSetupStatus::ClaudeNotFound,
            HookSetupStatus::Error,
        ] {
            assert!(try_enable_monitoring(setup, &enabled).is_err());
            assert!(!enabled.load(Ordering::Acquire));
        }

        assert!(try_enable_monitoring(HookSetupStatus::Ready, &enabled).is_ok());
        assert!(enabled.load(Ordering::Acquire));
    }

    #[test]
    fn retry_result_maps_every_install_outcome() {
        assert!(retry_setup_result(&hook_install::InstallOutcome::Installed).is_ok());
        assert!(retry_setup_result(&hook_install::InstallOutcome::AlreadyInstalled).is_ok());
        assert!(retry_setup_result(&hook_install::InstallOutcome::ClaudeNotFound).is_err());
        assert!(retry_setup_result(&hook_install::InstallOutcome::Error("test".into())).is_err());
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
}
