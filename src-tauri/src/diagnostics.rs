use chrono::{SecondsFormat, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, TryLockError};

#[cfg(unix)]
use std::ffi::{CStr, CString};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
#[cfg(unix)]
use std::os::unix::io::{AsRawFd, FromRawFd};

const DIAGNOSTIC_SCHEMA_VERSION: u8 = 1;
const EXPORT_SCHEMA_VERSION: u8 = 1;
const EVENT_FILE_NAME: &str = "events.jsonl";
const RUN_MARKER_FILE_NAME: &str = "run-state.json";
const RETENTION_DAYS: u16 = 7;
const RETENTION_MS: i64 = RETENTION_DAYS as i64 * 24 * 60 * 60 * 1_000;
const MAX_LOCAL_BYTES: usize = 5 * 1024 * 1024;
const MAX_EVENT_LINE_BYTES: usize = 2_048;
const MAX_MARKER_BYTES: usize = 4_096;
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const PRIVATE_FILE_MODE: u32 = 0o600;

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiagnosticEvent {
    AppStarted,
    PreviousRunUnclean,
    AppCleanExit,
    ProcessPanicDetected,
    ServerListenerReady,
    StatePersistenceReady,
    StatePersistenceUnavailable,
    HookSetupReady,
    HookSetupClaudeUnavailable,
    HookSetupCodexUnavailable,
    HookReviewRequired,
    HookSetupFailed,
    CodexConnected,
    NotificationFailed,
    NotificationTestFailed,
    MonitoringEnabled,
    MonitoringPaused,
    ClaudeDisconnected,
    CodexDisconnected,
    ActivityCleared,
    DiagnosticExportCreated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DiagnosticLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DiagnosticEventName {
    AppStarted,
    PreviousRunUnclean,
    AppCleanExit,
    ProcessPanicDetected,
    ServerListenerReady,
    StatePersistenceReady,
    StatePersistenceUnavailable,
    HookSetupReady,
    HookSetupClaudeUnavailable,
    HookSetupCodexUnavailable,
    HookReviewRequired,
    HookSetupFailed,
    CodexConnected,
    NotificationFailed,
    NotificationTestFailed,
    MonitoringEnabled,
    MonitoringPaused,
    ClaudeDisconnected,
    CodexDisconnected,
    ActivityCleared,
    DiagnosticExportCreated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DiagnosticComponent {
    App,
    LocalServer,
    State,
    HookSetup,
    Notifications,
    Monitoring,
    Diagnostics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DiagnosticOutcome {
    Started,
    Succeeded,
    Failed,
    Unavailable,
    Detected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DiagnosticErrorCode {
    PreviousRunDidNotExitCleanly,
    ProcessPanicked,
    StatePersistenceUnavailable,
    HookSetupFailed,
    NotificationSubmissionFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum BuildChannel {
    Development,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OsFamily {
    Macos,
    Windows,
    Linux,
    Ios,
    Android,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CpuArchitecture {
    Aarch64,
    X86_64,
    X86,
    Arm,
    Other,
}

#[derive(Debug, Clone, Copy)]
struct EventSpecification {
    level: DiagnosticLevel,
    name: DiagnosticEventName,
    component: DiagnosticComponent,
    outcome: DiagnosticOutcome,
    error_code: Option<DiagnosticErrorCode>,
}

impl DiagnosticEvent {
    fn specification(self) -> EventSpecification {
        use DiagnosticComponent as Component;
        use DiagnosticErrorCode as ErrorCode;
        use DiagnosticEventName as Name;
        use DiagnosticLevel as Level;
        use DiagnosticOutcome as Outcome;

        match self {
            Self::AppStarted => EventSpecification {
                level: Level::Info,
                name: Name::AppStarted,
                component: Component::App,
                outcome: Outcome::Started,
                error_code: None,
            },
            Self::PreviousRunUnclean => EventSpecification {
                level: Level::Warning,
                name: Name::PreviousRunUnclean,
                component: Component::App,
                outcome: Outcome::Detected,
                error_code: Some(ErrorCode::PreviousRunDidNotExitCleanly),
            },
            Self::AppCleanExit => EventSpecification {
                level: Level::Info,
                name: Name::AppCleanExit,
                component: Component::App,
                outcome: Outcome::Succeeded,
                error_code: None,
            },
            Self::ProcessPanicDetected => EventSpecification {
                level: Level::Error,
                name: Name::ProcessPanicDetected,
                component: Component::App,
                outcome: Outcome::Detected,
                error_code: Some(ErrorCode::ProcessPanicked),
            },
            Self::ServerListenerReady => EventSpecification {
                level: Level::Info,
                name: Name::ServerListenerReady,
                component: Component::LocalServer,
                outcome: Outcome::Succeeded,
                error_code: None,
            },
            Self::StatePersistenceReady => EventSpecification {
                level: Level::Info,
                name: Name::StatePersistenceReady,
                component: Component::State,
                outcome: Outcome::Succeeded,
                error_code: None,
            },
            Self::StatePersistenceUnavailable => EventSpecification {
                level: Level::Error,
                name: Name::StatePersistenceUnavailable,
                component: Component::State,
                outcome: Outcome::Failed,
                error_code: Some(ErrorCode::StatePersistenceUnavailable),
            },
            Self::HookSetupReady => EventSpecification {
                level: Level::Info,
                name: Name::HookSetupReady,
                component: Component::HookSetup,
                outcome: Outcome::Succeeded,
                error_code: None,
            },
            Self::HookSetupClaudeUnavailable => EventSpecification {
                level: Level::Info,
                name: Name::HookSetupClaudeUnavailable,
                component: Component::HookSetup,
                outcome: Outcome::Unavailable,
                error_code: None,
            },
            Self::HookSetupCodexUnavailable => EventSpecification {
                level: Level::Info,
                name: Name::HookSetupCodexUnavailable,
                component: Component::HookSetup,
                outcome: Outcome::Unavailable,
                error_code: None,
            },
            Self::HookReviewRequired => EventSpecification {
                level: Level::Info,
                name: Name::HookReviewRequired,
                component: Component::HookSetup,
                outcome: Outcome::Started,
                error_code: None,
            },
            Self::HookSetupFailed => EventSpecification {
                level: Level::Error,
                name: Name::HookSetupFailed,
                component: Component::HookSetup,
                outcome: Outcome::Failed,
                error_code: Some(ErrorCode::HookSetupFailed),
            },
            Self::CodexConnected => EventSpecification {
                level: Level::Info,
                name: Name::CodexConnected,
                component: Component::HookSetup,
                outcome: Outcome::Succeeded,
                error_code: None,
            },
            Self::NotificationFailed | Self::NotificationTestFailed => EventSpecification {
                level: Level::Warning,
                name: if self == Self::NotificationTestFailed {
                    Name::NotificationTestFailed
                } else {
                    Name::NotificationFailed
                },
                component: Component::Notifications,
                outcome: Outcome::Failed,
                error_code: Some(ErrorCode::NotificationSubmissionFailed),
            },
            Self::MonitoringEnabled => EventSpecification {
                level: Level::Info,
                name: Name::MonitoringEnabled,
                component: Component::Monitoring,
                outcome: Outcome::Succeeded,
                error_code: None,
            },
            Self::MonitoringPaused => EventSpecification {
                level: Level::Info,
                name: Name::MonitoringPaused,
                component: Component::Monitoring,
                outcome: Outcome::Succeeded,
                error_code: None,
            },
            Self::ClaudeDisconnected => EventSpecification {
                level: Level::Info,
                name: Name::ClaudeDisconnected,
                component: Component::HookSetup,
                outcome: Outcome::Succeeded,
                error_code: None,
            },
            Self::CodexDisconnected => EventSpecification {
                level: Level::Info,
                name: Name::CodexDisconnected,
                component: Component::HookSetup,
                outcome: Outcome::Succeeded,
                error_code: None,
            },
            Self::ActivityCleared => EventSpecification {
                level: Level::Info,
                name: Name::ActivityCleared,
                component: Component::State,
                outcome: Outcome::Succeeded,
                error_code: None,
            },
            Self::DiagnosticExportCreated => EventSpecification {
                level: Level::Info,
                name: Name::DiagnosticExportCreated,
                component: Component::Diagnostics,
                outcome: Outcome::Succeeded,
                error_code: None,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredDiagnosticEvent {
    schema_version: u8,
    timestamp_utc_ms: i64,
    level: DiagnosticLevel,
    event: DiagnosticEventName,
    app_version: String,
    build_channel: BuildChannel,
    os_family: OsFamily,
    architecture: CpuArchitecture,
    component: DiagnosticComponent,
    outcome: DiagnosticOutcome,
    error_code: Option<DiagnosticErrorCode>,
}

impl StoredDiagnosticEvent {
    fn new(event: DiagnosticEvent, timestamp_utc_ms: i64, app_version: &str) -> Self {
        let specification = event.specification();
        Self {
            schema_version: DIAGNOSTIC_SCHEMA_VERSION,
            timestamp_utc_ms,
            level: specification.level,
            event: specification.name,
            app_version: app_version.to_owned(),
            build_channel: current_build_channel(),
            os_family: current_os_family(),
            architecture: current_architecture(),
            component: specification.component,
            outcome: specification.outcome,
            error_code: specification.error_code,
        }
    }

    fn is_valid_at(&self, now_utc_ms: i64) -> bool {
        self.schema_version == DIAGNOSTIC_SCHEMA_VERSION
            && is_safe_version(&self.app_version)
            && self.timestamp_utc_ms >= now_utc_ms.saturating_sub(RETENTION_MS)
            && self.timestamp_utc_ms <= now_utc_ms.saturating_add(24 * 60 * 60 * 1_000)
            && self.matches_specification()
    }

    fn matches_specification(&self) -> bool {
        let expected = match self.event {
            DiagnosticEventName::AppStarted => DiagnosticEvent::AppStarted,
            DiagnosticEventName::PreviousRunUnclean => DiagnosticEvent::PreviousRunUnclean,
            DiagnosticEventName::AppCleanExit => DiagnosticEvent::AppCleanExit,
            DiagnosticEventName::ProcessPanicDetected => DiagnosticEvent::ProcessPanicDetected,
            DiagnosticEventName::ServerListenerReady => DiagnosticEvent::ServerListenerReady,
            DiagnosticEventName::StatePersistenceReady => DiagnosticEvent::StatePersistenceReady,
            DiagnosticEventName::StatePersistenceUnavailable => {
                DiagnosticEvent::StatePersistenceUnavailable
            }
            DiagnosticEventName::HookSetupReady => DiagnosticEvent::HookSetupReady,
            DiagnosticEventName::HookSetupClaudeUnavailable => {
                DiagnosticEvent::HookSetupClaudeUnavailable
            }
            DiagnosticEventName::HookSetupCodexUnavailable => {
                DiagnosticEvent::HookSetupCodexUnavailable
            }
            DiagnosticEventName::HookReviewRequired => DiagnosticEvent::HookReviewRequired,
            DiagnosticEventName::HookSetupFailed => DiagnosticEvent::HookSetupFailed,
            DiagnosticEventName::CodexConnected => DiagnosticEvent::CodexConnected,
            DiagnosticEventName::NotificationFailed => DiagnosticEvent::NotificationFailed,
            DiagnosticEventName::NotificationTestFailed => DiagnosticEvent::NotificationTestFailed,
            DiagnosticEventName::MonitoringEnabled => DiagnosticEvent::MonitoringEnabled,
            DiagnosticEventName::MonitoringPaused => DiagnosticEvent::MonitoringPaused,
            DiagnosticEventName::ClaudeDisconnected => DiagnosticEvent::ClaudeDisconnected,
            DiagnosticEventName::CodexDisconnected => DiagnosticEvent::CodexDisconnected,
            DiagnosticEventName::ActivityCleared => DiagnosticEvent::ActivityCleared,
            DiagnosticEventName::DiagnosticExportCreated => {
                DiagnosticEvent::DiagnosticExportCreated
            }
        }
        .specification();

        self.level == expected.level
            && self.component == expected.component
            && self.outcome == expected.outcome
            && self.error_code == expected.error_code
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunMarker {
    schema_version: u8,
    app_version: String,
    started_at_utc_ms: i64,
    status: RunStatus,
    finished_at_utc_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RunStatus {
    InProgress,
    Clean,
}

impl RunMarker {
    fn is_well_formed(&self) -> bool {
        self.schema_version == DIAGNOSTIC_SCHEMA_VERSION
            && is_safe_version(&self.app_version)
            && match (self.status, self.finished_at_utc_ms) {
                (RunStatus::InProgress, None) => true,
                (RunStatus::Clean, Some(finished)) => finished >= self.started_at_utc_ms,
                _ => false,
            }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct DiagnosticExport {
    schema_version: u8,
    generated_at_utc_minute: String,
    application: ExportApplication,
    local_retention: ExportRetention,
    current_run: ExportCurrentRun,
    privacy: ExportPrivacy,
    event_count: usize,
    events: Vec<ExportedDiagnosticEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct ExportApplication {
    app_version: String,
    build_channel: BuildChannel,
    os_family: OsFamily,
    architecture: CpuArchitecture,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct ExportRetention {
    days: u16,
    maximum_local_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct ExportCurrentRun {
    previous_run_unclean_detected: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
struct ExportPrivacy {
    contains_prompt_content: bool,
    contains_file_or_project_paths: bool,
    contains_claude_session_identifiers: bool,
    contains_codex_session_identifiers: bool,
    contains_raw_application_logs: bool,
    uploaded_automatically: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct ExportedDiagnosticEvent {
    timestamp_utc_minute: String,
    level: DiagnosticLevel,
    event: DiagnosticEventName,
    app_version: String,
    build_channel: BuildChannel,
    os_family: OsFamily,
    architecture: CpuArchitecture,
    component: DiagnosticComponent,
    outcome: DiagnosticOutcome,
    error_code: Option<DiagnosticErrorCode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DiagnosticCommandErrorCode {
    StorageUnavailable,
    InvalidDestination,
    DestinationAlreadyExists,
    ExportWriteFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct DiagnosticCommandError {
    error_code: DiagnosticCommandErrorCode,
}

impl DiagnosticCommandError {
    fn new(error_code: DiagnosticCommandErrorCode) -> Self {
        Self { error_code }
    }
}

pub(crate) struct Diagnostics {
    store: Option<Mutex<DiagnosticStore>>,
    app_version: String,
    run_marker: Option<RunMarker>,
    previous_run_unclean: bool,
    clean_exit_finished: AtomicBool,
}

impl Diagnostics {
    pub(crate) fn initialize(path: PathBuf, is_primary_instance: bool) -> Self {
        Self::initialize_at(
            path,
            is_primary_instance,
            now_utc_ms(),
            env!("BREATHER_BUILD_VERSION"),
        )
        .unwrap_or_else(|_| Self::disabled(env!("BREATHER_BUILD_VERSION")))
    }

    fn initialize_at(
        path: PathBuf,
        is_primary_instance: bool,
        now: i64,
        app_version: &str,
    ) -> io::Result<Self> {
        if !is_primary_instance {
            return Ok(Self::disabled(app_version));
        }

        if !is_safe_version(app_version) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "application version is not safe for diagnostics",
            ));
        }

        let mut store = DiagnosticStore::open(&path)?;
        // Validate the event file before claiming the run marker. A FIFO,
        // symlink, or other special leaf therefore disables diagnostics
        // without changing either leaf.
        store.load_events(now)?;

        let previous_run_unclean = store.previous_run_was_unclean()?;
        let run_marker = RunMarker {
            schema_version: DIAGNOSTIC_SCHEMA_VERSION,
            app_version: app_version.to_owned(),
            started_at_utc_ms: now,
            status: RunStatus::InProgress,
            finished_at_utc_ms: None,
        };
        store.write_marker(&run_marker)?;
        if previous_run_unclean {
            store.append(
                StoredDiagnosticEvent::new(DiagnosticEvent::PreviousRunUnclean, now, app_version),
                now,
            )?;
        }
        store.append(
            StoredDiagnosticEvent::new(DiagnosticEvent::AppStarted, now, app_version),
            now,
        )?;

        Ok(Self {
            store: Some(Mutex::new(store)),
            app_version: app_version.to_owned(),
            run_marker: Some(run_marker),
            previous_run_unclean,
            clean_exit_finished: AtomicBool::new(false),
        })
    }

    fn disabled(app_version: &str) -> Self {
        Self {
            store: None,
            app_version: app_version.to_owned(),
            run_marker: None,
            previous_run_unclean: false,
            clean_exit_finished: AtomicBool::new(false),
        }
    }

    pub(crate) fn unavailable() -> Self {
        Self::disabled(env!("BREATHER_BUILD_VERSION"))
    }

    pub(crate) fn record(&self, event: DiagnosticEvent) {
        let _ = self.record_at(event, now_utc_ms());
    }

    pub(crate) fn maintain(&self) {
        let _ = self.maintain_at(now_utc_ms());
    }

    fn maintain_at(&self, now: i64) -> io::Result<()> {
        let Some(store) = &self.store else {
            return Ok(());
        };
        let mut store = store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        store.compact(now)
    }

    fn record_at(&self, event: DiagnosticEvent, now: i64) -> io::Result<()> {
        let Some(store) = &self.store else {
            return Ok(());
        };
        let mut store = store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        store.append(
            StoredDiagnosticEvent::new(event, now, &self.app_version),
            now,
        )
    }

    pub(crate) fn record_panic(&self) {
        let Some(store) = &self.store else {
            return;
        };
        let now = now_utc_ms();
        match store.try_lock() {
            Ok(mut store) => {
                let _ = store.append(
                    StoredDiagnosticEvent::new(
                        DiagnosticEvent::ProcessPanicDetected,
                        now,
                        &self.app_version,
                    ),
                    now,
                );
            }
            Err(TryLockError::Poisoned(poisoned)) => {
                let mut store = poisoned.into_inner();
                let _ = store.append(
                    StoredDiagnosticEvent::new(
                        DiagnosticEvent::ProcessPanicDetected,
                        now,
                        &self.app_version,
                    ),
                    now,
                );
            }
            Err(TryLockError::WouldBlock) => {}
        }
    }

    pub(crate) fn finish_cleanly(&self) {
        self.finish_cleanly_at(now_utc_ms());
    }

    fn finish_cleanly_at(&self, now: i64) {
        if self
            .clean_exit_finished
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let Some(store) = &self.store else {
            return;
        };
        let mut store = store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = store.append(
            StoredDiagnosticEvent::new(DiagnosticEvent::AppCleanExit, now, &self.app_version),
            now,
        );
        if let Some(marker) = &self.run_marker {
            let clean_marker = RunMarker {
                status: RunStatus::Clean,
                finished_at_utc_ms: Some(now),
                ..marker.clone()
            };
            let _ = store.write_marker(&clean_marker);
        }
    }

    pub(crate) fn preview(&self) -> Result<DiagnosticExport, DiagnosticCommandError> {
        self.preview_at(now_utc_ms())
    }

    fn preview_at(&self, now: i64) -> Result<DiagnosticExport, DiagnosticCommandError> {
        let Some(store) = &self.store else {
            return Err(DiagnosticCommandError::new(
                DiagnosticCommandErrorCode::StorageUnavailable,
            ));
        };
        let store = store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let events = store.load_events(now).map_err(|_| {
            DiagnosticCommandError::new(DiagnosticCommandErrorCode::StorageUnavailable)
        })?;
        let events = events
            .into_iter()
            .filter_map(|event| {
                Some(ExportedDiagnosticEvent {
                    timestamp_utc_minute: format_utc_minute(event.timestamp_utc_ms)?,
                    level: event.level,
                    event: event.event,
                    app_version: event.app_version,
                    build_channel: event.build_channel,
                    os_family: event.os_family,
                    architecture: event.architecture,
                    component: event.component,
                    outcome: event.outcome,
                    error_code: event.error_code,
                })
            })
            .collect::<Vec<_>>();

        Ok(DiagnosticExport {
            schema_version: EXPORT_SCHEMA_VERSION,
            generated_at_utc_minute: format_utc_minute(now).ok_or_else(|| {
                DiagnosticCommandError::new(DiagnosticCommandErrorCode::StorageUnavailable)
            })?,
            application: ExportApplication {
                app_version: self.app_version.clone(),
                build_channel: current_build_channel(),
                os_family: current_os_family(),
                architecture: current_architecture(),
            },
            local_retention: ExportRetention {
                days: RETENTION_DAYS,
                maximum_local_bytes: MAX_LOCAL_BYTES,
            },
            current_run: ExportCurrentRun {
                previous_run_unclean_detected: self.previous_run_unclean,
            },
            privacy: ExportPrivacy::default(),
            event_count: events.len(),
            events,
        })
    }

    pub(crate) fn export_to(
        &self,
        destination: &Path,
    ) -> Result<DiagnosticExport, DiagnosticCommandError> {
        if destination.as_os_str().is_empty() || destination.file_name().is_none() {
            return Err(DiagnosticCommandError::new(
                DiagnosticCommandErrorCode::InvalidDestination,
            ));
        }
        let export = self.preview()?;
        let bytes = serde_json::to_vec_pretty(&export).map_err(|_| {
            DiagnosticCommandError::new(DiagnosticCommandErrorCode::ExportWriteFailed)
        })?;
        write_new_private_export(destination, &bytes).map_err(|error| {
            let code = if error.kind() == io::ErrorKind::AlreadyExists {
                DiagnosticCommandErrorCode::DestinationAlreadyExists
            } else {
                DiagnosticCommandErrorCode::ExportWriteFailed
            };
            DiagnosticCommandError::new(code)
        })?;
        self.record(DiagnosticEvent::DiagnosticExportCreated);
        Ok(export)
    }
}

pub(crate) fn install_panic_hook(diagnostics: Arc<Diagnostics>) {
    std::panic::set_hook(Box::new(move |_| diagnostics.record_panic()));
}

struct DiagnosticStore {
    directory: DiagnosticDirectory,
}

impl DiagnosticStore {
    fn open(path: &Path) -> io::Result<Self> {
        Ok(Self {
            directory: DiagnosticDirectory::open(path)?,
        })
    }

    fn previous_run_was_unclean(&self) -> io::Result<bool> {
        let Some(file) = self
            .directory
            .read_named_tail(RUN_MARKER_FILE_NAME, MAX_MARKER_BYTES)?
        else {
            return Ok(false);
        };
        let marker = serde_json::from_slice::<RunMarker>(&file.bytes).ok();
        Ok(!matches!(
            marker,
            Some(marker) if marker.is_well_formed() && marker.status == RunStatus::Clean
        ))
    }

    fn write_marker(&self, marker: &RunMarker) -> io::Result<()> {
        let bytes = serde_json::to_vec(marker).map_err(io::Error::other)?;
        self.directory
            .atomic_write_named(RUN_MARKER_FILE_NAME, &bytes)
    }

    fn append(&mut self, event: StoredDiagnosticEvent, now: i64) -> io::Result<()> {
        let mut events = self.load_events(now)?;
        events.push(event);
        let bytes = encode_bounded_events(events)?;
        self.directory.atomic_write_named(EVENT_FILE_NAME, &bytes)
    }

    fn compact(&mut self, now: i64) -> io::Result<()> {
        let events = self.load_events(now)?;
        let bytes = encode_bounded_events(events)?;
        self.directory.atomic_write_named(EVENT_FILE_NAME, &bytes)
    }

    fn load_events(&self, now: i64) -> io::Result<Vec<StoredDiagnosticEvent>> {
        let Some(file) = self
            .directory
            .read_named_tail(EVENT_FILE_NAME, MAX_LOCAL_BYTES)?
        else {
            return Ok(Vec::new());
        };
        let mut bytes = file.bytes;
        if file.started_mid_line {
            if let Some(newline) = bytes.iter().position(|byte| *byte == b'\n') {
                bytes.drain(..=newline);
            } else {
                bytes.clear();
            }
        }

        Ok(bytes
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty() && line.len() <= MAX_EVENT_LINE_BYTES)
            .filter_map(|line| serde_json::from_slice::<StoredDiagnosticEvent>(line).ok())
            .filter(|event| event.is_valid_at(now))
            .collect())
    }
}

fn encode_bounded_events(events: Vec<StoredDiagnosticEvent>) -> io::Result<Vec<u8>> {
    let mut encoded = Vec::with_capacity(events.len());
    for event in events {
        let mut line = serde_json::to_vec(&event).map_err(io::Error::other)?;
        if line.len() > MAX_EVENT_LINE_BYTES {
            continue;
        }
        line.push(b'\n');
        encoded.push(line);
    }

    let mut retained_reversed = Vec::new();
    let mut total = 0usize;
    for line in encoded.into_iter().rev() {
        if total.saturating_add(line.len()) > MAX_LOCAL_BYTES {
            break;
        }
        total += line.len();
        retained_reversed.push(line);
    }

    let mut output = Vec::with_capacity(total);
    for line in retained_reversed.into_iter().rev() {
        output.extend_from_slice(&line);
    }
    Ok(output)
}

struct ReadNamedFile {
    bytes: Vec<u8>,
    started_mid_line: bool,
}

#[cfg(unix)]
struct DiagnosticDirectory {
    directory: File,
}

#[cfg(not(unix))]
struct DiagnosticDirectory {
    path: PathBuf,
}

#[cfg(unix)]
impl DiagnosticDirectory {
    fn open(path: &Path) -> io::Result<Self> {
        let parent_path = path.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "diagnostic directory path has no parent",
            )
        })?;
        let child_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "diagnostic directory name is not a safe UTF-8 leaf",
                )
            })?;
        let parent = open_owned_directory(parent_path)?;
        let encoded_child = c_file_name(child_name)?;
        let mkdir_result = unsafe {
            libc::mkdirat(
                parent.as_raw_fd(),
                encoded_child.as_ptr(),
                PRIVATE_DIRECTORY_MODE as libc::mode_t,
            )
        };
        if mkdir_result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error);
            }
        }
        let descriptor = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                encoded_child.as_ptr(),
                libc::O_RDONLY
                    | libc::O_DIRECTORY
                    | libc::O_NONBLOCK
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC,
            )
        };
        if descriptor < 0 {
            return Err(io::Error::last_os_error());
        }
        let directory = unsafe { File::from_raw_fd(descriptor) };
        let metadata = directory.metadata()?;
        if !metadata.file_type().is_dir() || metadata.uid() != unsafe { libc::geteuid() } {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "diagnostic directory is not a private owned directory",
            ));
        }
        directory.set_permissions(fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))?;
        parent.sync_all()?;

        let opened = Self { directory };
        opened.cleanup_stale_temp_files()?;
        Ok(opened)
    }

    fn read_named_tail(&self, name: &str, limit: usize) -> io::Result<Option<ReadNamedFile>> {
        let mut file = match self.open_regular_file(name) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let metadata = file.metadata()?;
        let started_mid_line = metadata.len() > limit as u64;
        if started_mid_line {
            file.seek(SeekFrom::End(-(limit as i64)))?;
        }
        let mut bytes = Vec::with_capacity(metadata.len().min(limit as u64) as usize);
        (&mut file).take(limit as u64).read_to_end(&mut bytes)?;
        Ok(Some(ReadNamedFile {
            bytes,
            started_mid_line,
        }))
    }

    fn atomic_write_named(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        // Reject special destination leaves before the atomic rename. A leaf
        // swapped to a symlink afterwards is replaced as a directory entry;
        // renameat never follows it to its target.
        match self.open_regular_file(name) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }

        for _ in 0..1_000 {
            let temp_id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let temp_name = format!(".{name}.tmp-{}-{temp_id}", std::process::id());
            let mut temp = match self.create_private_file(&temp_name) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            };
            let write_result = temp.write_all(bytes).and_then(|_| temp.sync_all());
            drop(temp);
            let result = write_result
                .and_then(|_| self.rename_named(&temp_name, name))
                .and_then(|_| self.directory.sync_all());
            if result.is_err() {
                self.unlink_named(&temp_name).ok();
            }
            return result;
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a diagnostic temporary file",
        ))
    }

    fn open_regular_file(&self, name: &str) -> io::Result<File> {
        let file = self.open_file_at(
            name,
            libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0,
        )?;
        let metadata = file.metadata()?;
        if !metadata.file_type().is_file()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.nlink() != 1
            || metadata.mode() & 0o777 != PRIVATE_FILE_MODE
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "diagnostic leaf must be a private owned regular file",
            ));
        }
        Ok(file)
    }

    fn create_private_file(&self, name: &str) -> io::Result<File> {
        let file = self.open_file_at(
            name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            PRIVATE_FILE_MODE,
        )?;
        file.set_permissions(fs::Permissions::from_mode(PRIVATE_FILE_MODE))?;
        Ok(file)
    }

    fn open_file_at(&self, name: &str, flags: libc::c_int, mode: u32) -> io::Result<File> {
        let name = c_file_name(name)?;
        let descriptor = unsafe {
            libc::openat(
                self.directory.as_raw_fd(),
                name.as_ptr(),
                flags,
                mode as libc::c_uint,
            )
        };
        if descriptor < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(unsafe { File::from_raw_fd(descriptor) })
        }
    }

    fn rename_named(&self, from: &str, to: &str) -> io::Result<()> {
        let from = c_file_name(from)?;
        let to = c_file_name(to)?;
        let result = unsafe {
            libc::renameat(
                self.directory.as_raw_fd(),
                from.as_ptr(),
                self.directory.as_raw_fd(),
                to.as_ptr(),
            )
        };
        if result < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    fn unlink_named(&self, name: &str) -> io::Result<()> {
        let name = c_file_name(name)?;
        let result = unsafe { libc::unlinkat(self.directory.as_raw_fd(), name.as_ptr(), 0) };
        if result < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    fn cleanup_stale_temp_files(&self) -> io::Result<()> {
        let duplicate = unsafe {
            libc::fcntl(
                self.directory.as_raw_fd(),
                libc::F_DUPFD_CLOEXEC,
                0 as libc::c_int,
            )
        };
        if duplicate < 0 {
            return Err(io::Error::last_os_error());
        }
        let stream = unsafe { libc::fdopendir(duplicate) };
        if stream.is_null() {
            unsafe { libc::close(duplicate) };
            return Err(io::Error::last_os_error());
        }
        let stream = DirectoryStream(stream);

        loop {
            let entry = unsafe { libc::readdir(stream.0) };
            if entry.is_null() {
                break;
            }
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            if !is_diagnostic_temp_name(name.to_bytes()) {
                continue;
            }
            let result = unsafe {
                libc::unlinkat(self.directory.as_raw_fd(), name.as_ptr(), 0 as libc::c_int)
            };
            if result < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::NotFound {
                    return Err(error);
                }
            }
        }
        self.directory.sync_all()
    }
}

#[cfg(unix)]
struct DirectoryStream(*mut libc::DIR);

#[cfg(unix)]
impl Drop for DirectoryStream {
    fn drop(&mut self) {
        unsafe { libc::closedir(self.0) };
    }
}

#[cfg(not(unix))]
impl DiagnosticDirectory {
    fn open(path: &Path) -> io::Result<Self> {
        prepare_diagnostic_directory(path)?;
        Ok(Self {
            path: path.to_owned(),
        })
    }

    fn read_named_tail(&self, name: &str, limit: usize) -> io::Result<Option<ReadNamedFile>> {
        let path = self.path.join(name);
        let mut file = match OpenOptions::new().read(true).open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let metadata = file.metadata()?;
        if !metadata.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "diagnostic leaf must be a regular file",
            ));
        }
        let started_mid_line = metadata.len() > limit as u64;
        if started_mid_line {
            file.seek(SeekFrom::End(-(limit as i64)))?;
        }
        let mut bytes = Vec::new();
        file.take(limit as u64).read_to_end(&mut bytes)?;
        Ok(Some(ReadNamedFile {
            bytes,
            started_mid_line,
        }))
    }

    fn atomic_write_named(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let path = self.path.join(name);
        if let Ok(metadata) = fs::symlink_metadata(&path) {
            if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "diagnostic leaf must be a regular file",
                ));
            }
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)?;
        file.write_all(bytes)?;
        file.sync_all()
    }
}

#[cfg(not(unix))]
fn prepare_diagnostic_directory(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "diagnostic directory must be a real directory",
                ));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => fs::create_dir_all(path)?,
        Err(error) => return Err(error),
    }
    Ok(())
}

#[cfg(unix)]
fn open_owned_directory(path: &Path) -> io::Result<File> {
    let encoded_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "diagnostic parent path contains a null byte",
        )
    })?;
    let descriptor = unsafe {
        libc::open(
            encoded_path.as_ptr(),
            libc::O_RDONLY
                | libc::O_DIRECTORY
                | libc::O_NONBLOCK
                | libc::O_NOFOLLOW
                | libc::O_CLOEXEC,
        )
    };
    if descriptor < 0 {
        return Err(io::Error::last_os_error());
    }
    let directory = unsafe { File::from_raw_fd(descriptor) };
    let metadata = directory.metadata()?;
    if !metadata.file_type().is_dir() || metadata.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "diagnostic parent is not a private owned directory",
        ));
    }
    let path_metadata = fs::symlink_metadata(path)?;
    if path_metadata.file_type().is_symlink()
        || !path_metadata.file_type().is_dir()
        || path_metadata.dev() != metadata.dev()
        || path_metadata.ino() != metadata.ino()
    {
        return Err(io::Error::other(
            "diagnostic parent changed while its handle was opened",
        ));
    }
    directory.set_permissions(fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))?;
    Ok(directory)
}

#[cfg(unix)]
fn is_diagnostic_temp_name(name: &[u8]) -> bool {
    [EVENT_FILE_NAME, RUN_MARKER_FILE_NAME]
        .into_iter()
        .any(|base| {
            let prefix = format!(".{base}.tmp-");
            let Some(remainder) = name.strip_prefix(prefix.as_bytes()) else {
                return false;
            };
            let Some(separator) = remainder.iter().position(|byte| *byte == b'-') else {
                return false;
            };
            let process_id = &remainder[..separator];
            let temp_id = &remainder[separator + 1..];
            !process_id.is_empty()
                && !temp_id.is_empty()
                && process_id.iter().all(u8::is_ascii_digit)
                && temp_id.iter().all(u8::is_ascii_digit)
        })
}

#[cfg(unix)]
fn c_file_name(name: &str) -> io::Result<CString> {
    if name.as_bytes().contains(&b'/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "diagnostic file name contains a path separator",
        ));
    }
    CString::new(name).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "diagnostic file name contains a null byte",
        )
    })
}

fn write_new_private_export(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options
        .mode(PRIVATE_FILE_MODE)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let mut file = options.open(path)?;
    #[cfg(unix)]
    file.set_permissions(fs::Permissions::from_mode(PRIVATE_FILE_MODE))?;
    if !file.metadata()?.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "diagnostic export destination must be a regular file",
        ));
    }
    file.write_all(bytes)?;
    file.sync_all()
}

fn now_utc_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn format_utc_minute(timestamp_ms: i64) -> Option<String> {
    let minute = timestamp_ms.div_euclid(60_000).checked_mul(60_000)?;
    Utc.timestamp_millis_opt(minute)
        .single()
        .map(|timestamp| timestamp.to_rfc3339_opts(SecondsFormat::Secs, true))
}

fn is_safe_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 32
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+'))
}

fn current_build_channel() -> BuildChannel {
    if cfg!(debug_assertions) {
        BuildChannel::Development
    } else {
        BuildChannel::Release
    }
}

fn current_os_family() -> OsFamily {
    if cfg!(target_os = "macos") {
        OsFamily::Macos
    } else if cfg!(target_os = "windows") {
        OsFamily::Windows
    } else if cfg!(target_os = "linux") {
        OsFamily::Linux
    } else if cfg!(target_os = "ios") {
        OsFamily::Ios
    } else if cfg!(target_os = "android") {
        OsFamily::Android
    } else {
        OsFamily::Other
    }
}

fn current_architecture() -> CpuArchitecture {
    if cfg!(target_arch = "aarch64") {
        CpuArchitecture::Aarch64
    } else if cfg!(target_arch = "x86_64") {
        CpuArchitecture::X86_64
    } else if cfg!(target_arch = "x86") {
        CpuArchitecture::X86
    } else if cfg!(target_arch = "arm") {
        CpuArchitecture::Arm
    } else {
        CpuArchitecture::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::sync::Arc;

    const TEST_NOW: i64 = 1_800_000_000_000;
    const TEST_VERSION: &str = "1.2.3-test";

    struct TestDirectory {
        path: PathBuf,
    }

    impl TestDirectory {
        fn new() -> Self {
            for _ in 0..1_000 {
                let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!(
                    "breather-diagnostics-test-{}-{id}",
                    std::process::id()
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Self { path },
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("could not create test directory: {error}"),
                }
            }
            panic!("could not allocate a unique diagnostics test directory");
        }

        fn diagnostics_path(&self) -> PathBuf {
            self.path.join("diagnostics")
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.path).ok();
        }
    }

    fn initialize(test_directory: &TestDirectory) -> Diagnostics {
        Diagnostics::initialize_at(
            test_directory.diagnostics_path(),
            true,
            TEST_NOW,
            TEST_VERSION,
        )
        .unwrap()
    }

    fn append_line(path: &Path, line: &[u8]) {
        let mut file = OpenOptions::new().append(true).open(path).unwrap();
        file.write_all(line).unwrap();
        file.write_all(b"\n").unwrap();
        file.sync_all().unwrap();
    }

    #[test]
    fn stored_event_schema_is_an_exact_typed_allowlist() {
        let event = StoredDiagnosticEvent::new(
            DiagnosticEvent::StatePersistenceUnavailable,
            TEST_NOW,
            TEST_VERSION,
        );
        let value = serde_json::to_value(event).unwrap();
        let keys = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            keys,
            BTreeSet::from([
                "app_version",
                "architecture",
                "build_channel",
                "component",
                "error_code",
                "event",
                "level",
                "os_family",
                "outcome",
                "schema_version",
                "timestamp_utc_ms",
            ])
        );
        assert_eq!(value["event"], "state_persistence_unavailable");
        assert_eq!(value["error_code"], "state_persistence_unavailable");
        assert!(value.get("message").is_none());
        assert!(value.get("path").is_none());
        assert!(value.get("source_id").is_none());
        assert!(value.get("turn_id").is_none());
    }

    #[test]
    fn connection_and_notification_results_use_only_typed_diagnostic_fields() {
        for (event, key) in [
            (DiagnosticEvent::CodexConnected, "codex_connected"),
            (DiagnosticEvent::NotificationFailed, "notification_failed"),
            (
                DiagnosticEvent::NotificationTestFailed,
                "notification_test_failed",
            ),
        ] {
            let stored =
                StoredDiagnosticEvent::new(event, TEST_NOW, env!("BREATHER_BUILD_VERSION"));
            assert!(stored.is_valid_at(TEST_NOW));
            let exported = serde_json::to_value(stored).unwrap();
            assert_eq!(exported["event"], key);
            assert!(exported.get("message").is_none());
            if event != DiagnosticEvent::CodexConnected {
                assert_eq!(exported["error_code"], "notification_submission_failed");
            }
        }
    }

    #[test]
    fn primary_run_marker_distinguishes_unclean_and_clean_exits() {
        let temp = TestDirectory::new();
        let diagnostics_path = temp.diagnostics_path();

        let first = initialize(&temp);
        assert!(!first.previous_run_unclean);
        let marker: RunMarker =
            serde_json::from_slice(&fs::read(diagnostics_path.join(RUN_MARKER_FILE_NAME)).unwrap())
                .unwrap();
        assert_eq!(marker.status, RunStatus::InProgress);
        drop(first);

        let second = Diagnostics::initialize_at(
            diagnostics_path.clone(),
            true,
            TEST_NOW + 60_000,
            TEST_VERSION,
        )
        .unwrap();
        assert!(second.previous_run_unclean);
        assert!(second
            .preview_at(TEST_NOW + 60_000)
            .unwrap()
            .events
            .iter()
            .any(|event| event.event == DiagnosticEventName::PreviousRunUnclean));

        second.finish_cleanly_at(TEST_NOW + 60_000);
        second.finish_cleanly_at(TEST_NOW + 60_000);
        let marker: RunMarker =
            serde_json::from_slice(&fs::read(diagnostics_path.join(RUN_MARKER_FILE_NAME)).unwrap())
                .unwrap();
        assert_eq!(marker.status, RunStatus::Clean);
        assert_eq!(marker.finished_at_utc_ms, Some(TEST_NOW + 60_000));
        let clean_exit_count = second
            .preview_at(TEST_NOW + 60_000)
            .unwrap()
            .events
            .iter()
            .filter(|event| event.event == DiagnosticEventName::AppCleanExit)
            .count();
        assert_eq!(clean_exit_count, 1);
        drop(second);

        let third =
            Diagnostics::initialize_at(diagnostics_path, true, TEST_NOW + 120_000, TEST_VERSION)
                .unwrap();
        assert!(!third.previous_run_unclean);
    }

    #[test]
    fn secondary_instance_does_not_create_or_change_diagnostics() {
        let temp = TestDirectory::new();
        let path = temp.diagnostics_path();
        let diagnostics =
            Diagnostics::initialize_at(path.clone(), false, TEST_NOW, TEST_VERSION).unwrap();

        assert!(!path.exists());
        assert_eq!(
            diagnostics.preview_at(TEST_NOW).unwrap_err().error_code,
            DiagnosticCommandErrorCode::StorageUnavailable
        );
        diagnostics.finish_cleanly();
        assert!(!path.exists());
    }

    #[test]
    fn maintenance_removes_events_older_than_seven_days() {
        let temp = TestDirectory::new();
        let diagnostics = initialize(&temp);
        let event_path = temp.diagnostics_path().join(EVENT_FILE_NAME);
        let old_timestamp = TEST_NOW - RETENTION_MS - 1;
        let old = StoredDiagnosticEvent::new(
            DiagnosticEvent::HookSetupFailed,
            old_timestamp,
            TEST_VERSION,
        );
        append_line(&event_path, &serde_json::to_vec(&old).unwrap());

        diagnostics.maintain_at(TEST_NOW + 1).unwrap();

        let bytes = fs::read(event_path).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains(&old_timestamp.to_string()));
        assert!(diagnostics
            .preview_at(TEST_NOW + 1)
            .unwrap()
            .events
            .iter()
            .all(|event| event.timestamp_utc_minute != format_utc_minute(old_timestamp).unwrap()));
    }

    #[test]
    fn bounded_encoder_keeps_the_newest_events_under_five_mibibytes() {
        let events = (0..30_000)
            .map(|offset| {
                StoredDiagnosticEvent::new(
                    DiagnosticEvent::HookSetupReady,
                    TEST_NOW + offset,
                    TEST_VERSION,
                )
            })
            .collect::<Vec<_>>();

        let encoded = encode_bounded_events(events).unwrap();
        assert!(encoded.len() <= MAX_LOCAL_BYTES);
        assert_eq!(encoded.last(), Some(&b'\n'));
        let retained = encoded
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice::<StoredDiagnosticEvent>(line).unwrap())
            .collect::<Vec<_>>();
        assert!(retained.len() < 30_000);
        assert!(retained.first().unwrap().timestamp_utc_ms > TEST_NOW);
        assert_eq!(retained.last().unwrap().timestamp_utc_ms, TEST_NOW + 29_999);
    }

    #[test]
    fn export_rejects_unknown_fields_and_unsafe_versions_from_local_file() {
        let temp = TestDirectory::new();
        let diagnostics = initialize(&temp);
        let event_path = temp.diagnostics_path().join(EVENT_FILE_NAME);

        let valid =
            StoredDiagnosticEvent::new(DiagnosticEvent::HookSetupReady, TEST_NOW + 1, TEST_VERSION);
        let mut with_unknown_fields = serde_json::to_value(&valid).unwrap();
        let object = with_unknown_fields.as_object_mut().unwrap();
        object.insert(
            "prompt".into(),
            serde_json::json!("private-prompt-sentinel"),
        );
        object.insert("path".into(), serde_json::json!("/Users/private/project"));
        object.insert("source_id".into(), serde_json::json!("private-source"));
        append_line(
            &event_path,
            &serde_json::to_vec(&with_unknown_fields).unwrap(),
        );

        let mut unsafe_version = serde_json::to_value(valid).unwrap();
        unsafe_version["app_version"] = serde_json::json!("/Users/private/version");
        append_line(&event_path, &serde_json::to_vec(&unsafe_version).unwrap());

        let export = diagnostics.preview_at(TEST_NOW + 1).unwrap();
        let exported_events = serde_json::to_string(&export.events).unwrap();
        assert!(!exported_events.contains("private-prompt-sentinel"));
        assert!(!exported_events.contains("/Users/private"));
        assert!(!exported_events.contains("private-source"));
        assert!(!exported_events.contains("source_id"));
        assert_eq!(export.event_count, 1);
    }

    #[test]
    fn export_is_reconstructed_private_and_never_overwrites() {
        let temp = TestDirectory::new();
        let diagnostics = initialize(&temp);
        diagnostics
            .record_at(DiagnosticEvent::HookSetupFailed, TEST_NOW + 1)
            .unwrap();
        let destination = temp.path.join("breather-diagnostics.json");

        let export = diagnostics.export_to(&destination).unwrap();
        let on_disk: serde_json::Value =
            serde_json::from_slice(&fs::read(&destination).unwrap()).unwrap();
        assert_eq!(on_disk, serde_json::to_value(&export).unwrap());
        assert_eq!(on_disk["privacy"]["contains_prompt_content"], false);
        assert_eq!(
            on_disk["privacy"]["contains_claude_session_identifiers"],
            false
        );
        assert_eq!(on_disk["privacy"]["uploaded_automatically"], false);
        assert_eq!(on_disk["local_retention"]["days"], RETENTION_DAYS);
        assert_eq!(
            on_disk["local_retention"]["maximum_local_bytes"],
            MAX_LOCAL_BYTES
        );

        let original = fs::read(&destination).unwrap();
        let error = diagnostics.export_to(&destination).unwrap_err();
        assert_eq!(
            error.error_code,
            DiagnosticCommandErrorCode::DestinationAlreadyExists
        );
        assert_eq!(fs::read(&destination).unwrap(), original);

        #[cfg(unix)]
        {
            assert_eq!(
                fs::metadata(&destination).unwrap().mode() & 0o777,
                PRIVATE_FILE_MODE
            );
            let target = temp.path.join("export-target");
            fs::write(&target, b"do-not-overwrite").unwrap();
            let link = temp.path.join("export-link");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            let error = diagnostics.export_to(&link).unwrap_err();
            assert_eq!(
                error.error_code,
                DiagnosticCommandErrorCode::DestinationAlreadyExists
            );
            assert_eq!(fs::read(target).unwrap(), b"do-not-overwrite");
        }
    }

    #[cfg(unix)]
    #[test]
    fn diagnostic_directory_and_files_are_private() {
        let temp = TestDirectory::new();
        let diagnostics = initialize(&temp);
        let path = temp.diagnostics_path();
        assert_eq!(
            fs::metadata(&path).unwrap().mode() & 0o777,
            PRIVATE_DIRECTORY_MODE
        );
        assert_eq!(
            fs::metadata(path.join(EVENT_FILE_NAME)).unwrap().mode() & 0o777,
            PRIVATE_FILE_MODE
        );
        assert_eq!(
            fs::metadata(path.join(RUN_MARKER_FILE_NAME))
                .unwrap()
                .mode()
                & 0o777,
            PRIVATE_FILE_MODE
        );
        diagnostics.finish_cleanly();
        assert_eq!(
            fs::metadata(path.join(RUN_MARKER_FILE_NAME))
                .unwrap()
                .mode()
                & 0o777,
            PRIVATE_FILE_MODE
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_directory_and_special_leaves_are_rejected_without_clobbering() {
        let temp = TestDirectory::new();
        let external_parent = temp.path.join("external-parent");
        fs::create_dir(&external_parent).unwrap();
        let linked_parent = temp.path.join("linked-parent");
        std::os::unix::fs::symlink(&external_parent, &linked_parent).unwrap();
        assert!(Diagnostics::initialize_at(
            linked_parent.join("diagnostics"),
            true,
            TEST_NOW,
            TEST_VERSION
        )
        .is_err());
        assert!(fs::read_dir(&external_parent).unwrap().next().is_none());

        let target_directory = temp.path.join("target-directory");
        fs::create_dir(&target_directory).unwrap();
        let linked_directory = temp.path.join("linked-diagnostics");
        std::os::unix::fs::symlink(&target_directory, &linked_directory).unwrap();
        assert!(
            Diagnostics::initialize_at(linked_directory, true, TEST_NOW, TEST_VERSION).is_err()
        );
        assert!(fs::read_dir(&target_directory).unwrap().next().is_none());

        let diagnostics_path = temp.diagnostics_path();
        fs::create_dir(&diagnostics_path).unwrap();
        let target_file = temp.path.join("target-file");
        fs::write(&target_file, b"private-target-sentinel").unwrap();
        std::os::unix::fs::symlink(&target_file, diagnostics_path.join(EVENT_FILE_NAME)).unwrap();
        assert!(
            Diagnostics::initialize_at(diagnostics_path, true, TEST_NOW, TEST_VERSION).is_err()
        );
        assert_eq!(fs::read(target_file).unwrap(), b"private-target-sentinel");

        let hardlink_directory = temp.path.join("hardlink-diagnostics");
        fs::create_dir(&hardlink_directory).unwrap();
        let hardlink_target = temp.path.join("hardlink-target");
        fs::write(&hardlink_target, b"hardlink-target-sentinel").unwrap();
        fs::set_permissions(&hardlink_target, fs::Permissions::from_mode(0o644)).unwrap();
        fs::hard_link(&hardlink_target, hardlink_directory.join(EVENT_FILE_NAME)).unwrap();
        assert!(
            Diagnostics::initialize_at(hardlink_directory, true, TEST_NOW, TEST_VERSION).is_err()
        );
        assert_eq!(
            fs::metadata(&hardlink_target).unwrap().mode() & 0o777,
            0o644
        );
        assert_eq!(
            fs::read(hardlink_target).unwrap(),
            b"hardlink-target-sentinel"
        );
    }

    #[cfg(unix)]
    #[test]
    fn fifo_event_or_marker_leaf_is_rejected_without_blocking() {
        let temp = TestDirectory::new();
        let diagnostics_path = temp.diagnostics_path();
        let encoded = CString::new(diagnostics_path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(encoded.as_ptr(), 0o600) }, 0);
        assert!(
            Diagnostics::initialize_at(diagnostics_path, true, TEST_NOW, TEST_VERSION).is_err()
        );

        for leaf in [EVENT_FILE_NAME, RUN_MARKER_FILE_NAME] {
            let temp = TestDirectory::new();
            let diagnostics_path = temp.diagnostics_path();
            fs::create_dir(&diagnostics_path).unwrap();
            let fifo_path = diagnostics_path.join(leaf);
            let encoded = CString::new(fifo_path.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(encoded.as_ptr(), 0o600) }, 0);

            assert!(
                Diagnostics::initialize_at(diagnostics_path, true, TEST_NOW, TEST_VERSION).is_err()
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn startup_removes_only_exact_stale_atomic_temp_names() {
        let temp = TestDirectory::new();
        let diagnostics_path = temp.diagnostics_path();
        fs::create_dir(&diagnostics_path).unwrap();
        let stale_event = diagnostics_path.join(".events.jsonl.tmp-123-456");
        let stale_marker = diagnostics_path.join(".run-state.json.tmp-789-10");
        let unrelated = diagnostics_path.join(".events.jsonl.tmp-user-note");
        fs::write(&stale_event, vec![b'x'; 1_024 * 1_024]).unwrap();
        fs::write(&stale_marker, b"stale-marker").unwrap();
        fs::write(&unrelated, b"preserve-me").unwrap();

        let _diagnostics =
            Diagnostics::initialize_at(diagnostics_path, true, TEST_NOW, TEST_VERSION).unwrap();

        assert!(!stale_event.exists());
        assert!(!stale_marker.exists());
        assert_eq!(fs::read(unrelated).unwrap(), b"preserve-me");
        assert!(is_diagnostic_temp_name(b".events.jsonl.tmp-1-2"));
        assert!(!is_diagnostic_temp_name(b".events.jsonl.tmp-1-2-extra"));
        assert!(!is_diagnostic_temp_name(b"events.jsonl.tmp-1-2"));
    }

    #[test]
    fn concurrent_typed_writes_are_serialized_without_loss() {
        let temp = TestDirectory::new();
        let diagnostics = Arc::new(initialize(&temp));
        let threads = (0..32)
            .map(|offset| {
                let diagnostics = diagnostics.clone();
                std::thread::spawn(move || {
                    diagnostics
                        .record_at(DiagnosticEvent::HookSetupReady, TEST_NOW + offset + 1)
                        .unwrap();
                })
            })
            .collect::<Vec<_>>();
        for thread in threads {
            thread.join().unwrap();
        }

        let export = diagnostics.preview_at(TEST_NOW + 33).unwrap();
        assert_eq!(export.event_count, 33);
        assert_eq!(
            export
                .events
                .iter()
                .filter(|event| event.event == DiagnosticEventName::HookSetupReady)
                .count(),
            32
        );
    }
}
