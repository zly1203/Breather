use chrono::{Local, TimeZone};
use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Mutex,
};

#[cfg(unix)]
use std::ffi::CString;
#[cfg(not(unix))]
use std::fs::OpenOptions;
#[cfg(unix)]
use std::io::Read;
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};

/// How long before a session is considered stale (30 min).
const STALE_MS: i64 = 30 * 60 * 1000;
/// Bounded submission history shared by the two density windows.
pub(crate) const MAX_RECENT: usize = 60;
/// An idle gap this long is treated as a real restorative break. The work block
/// remains open until STALE_MS so a short break does not fragment history.
const RESTORATIVE_BREAK_MS: i64 = 5 * 60 * 1000;
/// A missing Stop must never make the activity clock run forever.
const MAX_TURN_MS: i64 = 30 * 60 * 1000;
const MAX_IN_FLIGHT: usize = 64;
const MAX_EVENT_RECEIPTS: usize = 256;
const FALLBACK_DEDUPE_MS: i64 = 1_000;

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
static NEXT_LEGACY_EVENT_ID: AtomicU64 = AtomicU64::new(0);
const STATE_FILE_NAME: &str = "state.json";
const CURRENT_SCHEMA_VERSION: u32 = 3;

const fn legacy_schema_version() -> u32 {
    1
}

const fn legacy_schema_version_u64() -> u64 {
    1
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionState {
    /// Wall-clock boundaries are retained for history. Fatigue and the UI use
    /// active_ms instead, so parallel Claude sessions never multiply time.
    pub start_time: i64,
    pub interaction_count: u32,
    /// UserPromptSubmit timestamps. Stop events are deliberately excluded so
    /// background completions cannot inflate prompting density.
    pub recent_interactions: Vec<i64>,
    pub last_reminder_time: Option<i64>,
    pub reminder_cooldown_until: Option<i64>,
    /// Credited active time in this work block. A running global segment is
    /// projected at read time and committed when the last concurrent turn ends.
    pub active_ms: u64,
    /// Active time since the last >=5 minute break. This is the input to the
    /// original 90-minute fatigue curve; the 30-minute history boundary is
    /// intentionally independent.
    pub continuous_active_ms: u64,
    pub active_segment_started_at: Option<i64>,
    pub in_flight: Vec<InFlightTurn>,
    /// A final timed-out turn can still provide a natural delivery point
    /// before a real break. Never restart its clock or persist this ticket.
    #[serde(skip)]
    pub(crate) capped_turn: Option<InFlightTurn>,
    pub last_all_idle_at: Option<i64>,
    pub last_break_duration_ms: Option<i64>,
    /// A resumed/new batch gets one complete turn without a reminder. This is
    /// cleared when all turns from that batch have reached Stop.
    pub suppress_reminders_until_idle: bool,
    pub recent_event_receipts: Vec<EventReceipt>,
    /// Keep fields written by a newer Breather version so an older build can
    /// update the state file without silently erasing them.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl SessionState {
    /// Overlapping turns can keep the first batch busy indefinitely. Both
    /// Stop handling and scoring end that grace at the same check-in boundary.
    pub(crate) fn check_in_boundary_ms(&self, intensity: u8) -> u64 {
        if self.last_reminder_time.is_some() {
            return 45 * 60_000;
        }
        Self::first_check_in_ms(intensity)
    }

    pub(crate) fn first_check_in_ms(intensity: u8) -> u64 {
        const LESS: u64 = 60 * 60_000;
        const DEFAULT: u64 = 45 * 60_000;
        const MORE: u64 = 25 * 60_000;

        let level = u64::from(intensity.clamp(1, 100));
        if level <= 50 {
            LESS - (LESS - DEFAULT) * (level - 1) / 49
        } else {
            DEFAULT - (DEFAULT - MORE) * (level - 50) / 50
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DayState {
    pub date: String,
    /// Kept for backwards compatibility and mirrored from active_ms.
    pub total_minutes: u32,
    pub active_ms: u64,
    pub sessions: u32,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for DayState {
    fn default() -> Self {
        Self {
            date: today_str(),
            total_minutes: 0,
            active_ms: 0,
            sessions: 0,
            extra: serde_json::Map::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionSummary {
    pub start_time: i64,
    pub end_time: i64,
    pub duration_minutes: u32,
    pub interaction_count: u32,
    pub date: String,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Max history entries to keep.
const MAX_HISTORY: usize = 50;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    /// Explicitly prevents an older app from rewriting a newer state format.
    /// Files created before versioning was introduced deserialize as v1.
    #[serde(default = "legacy_schema_version")]
    pub schema_version: u32,
    pub current_session: Option<SessionState>,
    pub today: DayState,
    pub last_session_summary: Option<SessionSummary>,
    pub history: Vec<SessionSummary>,
    pub intensity: u8, // 1 (gentle). 100 (attentive), default 50
    /// A successful explicit Start is persisted independently from the
    /// current on/off preference. This keeps Pause distinct from first-run
    /// onboarding and avoids treating webview localStorage as authority.
    pub monitoring_configured: bool,
    pub monitoring_enabled: bool,
    /// Missing provider fields belong to older Claude-only installations.
    #[serde(default)]
    pub monitoring_provider: MonitoringProvider,
    /// A deliberate Disconnect is different from Pause: Breather must not
    /// silently reinstall its Claude hooks on the next launch.
    pub claude_disconnected: bool,
    pub codex_disconnected: bool,
    /// Quarantined state cannot tell us whether the user disconnected.
    /// Only an explicit repair or disconnect can authorize hook edits again.
    pub codex_recovery_required: bool,
    /// Bounded terminal receipts also cover a completion arriving before its
    /// Submit, including when no work block exists yet.
    pub recent_terminal_receipts: Vec<EventReceipt>,
    /// Start of an explicit Pause/Disconnect interval that has not yet been
    /// reconciled by the next accepted Submit. This prevents disabled time
    /// from being backfilled as active work while preserving the research
    /// rule that a real >=5 minute idle period is restorative.
    pub monitoring_inactive_since: Option<i64>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MonitoringProvider {
    #[default]
    Claude,
    Codex,
}

impl AppState {
    pub fn selected_provider_disconnected(&self) -> bool {
        match self.monitoring_provider {
            MonitoringProvider::Claude => self.claude_disconnected,
            MonitoringProvider::Codex => self.codex_disconnected,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActivityEventKind {
    #[serde(rename = "UserPromptSubmit")]
    UserPromptSubmit,
    #[serde(rename = "Stop")]
    Stop,
    #[serde(rename = "Interrupt")]
    Interrupt,
    #[serde(rename = "SessionEnd")]
    SessionEnd,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InFlightTurn {
    pub source_id: Option<String>,
    pub turn_id: Option<String>,
    pub started_at: i64,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EventReceipt {
    pub kind: ActivityEventKind,
    pub source_id: Option<String>,
    pub turn_id: Option<String>,
    pub received_at: i64,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for EventReceipt {
    fn default() -> Self {
        Self {
            kind: ActivityEventKind::UserPromptSubmit,
            source_id: None,
            turn_id: None,
            received_at: 0,
            extra: serde_json::Map::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct EventOutcome {
    pub accepted: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    pub is_new_session: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    pub previous_summary: Option<SessionSummary>,
    /// Only an accepted Stop can be a notification delivery point.
    pub should_check_fatigue: bool,
}

impl EventOutcome {
    fn ignored() -> Self {
        Self {
            accepted: false,
            is_new_session: false,
            previous_summary: None,
            should_check_fatigue: false,
        }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            current_session: None,
            today: DayState::default(),
            last_session_summary: None,
            history: Vec::new(),
            intensity: 50,
            monitoring_configured: false,
            monitoring_enabled: false,
            monitoring_provider: MonitoringProvider::Codex,
            claude_disconnected: false,
            codex_disconnected: false,
            codex_recovery_required: false,
            recent_terminal_receipts: Vec::new(),
            monitoring_inactive_since: None,
            extra: serde_json::Map::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MonitoringPreference {
    pub provider: MonitoringProvider,
    pub configured: bool,
    pub enabled: bool,
    pub disconnected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PersistenceHealth {
    pub enabled: bool,
    pub write_pending: bool,
    pub recent_failure: bool,
}

pub struct StateManager {
    pub state: Mutex<AppState>,
    data_dir: PathBuf,
    // Sensitive state I/O is always relative to this long-lived directory
    // handle. Replacing `~/.breather` after activation therefore cannot
    // redirect reads, quarantine cleanup, or writes into another directory.
    state_directory: Mutex<Option<StateDirectory>>,
    // Only the process that owns the HTTP listener may persist state. Keeping
    // this false during construction prevents a losing second app instance
    // from writing the snapshot it loaded while shutting down.
    persistence_enabled: AtomicBool,
    // Mutations stay dirty until an atomic write has completed successfully.
    // A failed write therefore remains eligible for the next save attempt.
    dirty: AtomicBool,
    // Runtime write failures can happen repeatedly (for example, while a disk
    // is full). The app should explain the problem once without spamming.
    save_failure_reported: AtomicBool,
    // Runtime tickets are invalidated at every explicit stop boundary, even
    // if the user resumes before an already queued notification runs.
    monitoring_generation: AtomicU64,
    // Process-local connection evidence, never persisted or exported.
    codex_connection: Mutex<CodexConnection>,
}

#[derive(Default)]
struct CodexConnection {
    last_signal_at: Option<i64>,
    verified: bool,
    pending: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveStatus {
    Saved,
    Unchanged,
    Disabled,
}

#[derive(Debug)]
pub struct SaveError {
    source: io::Error,
    notify_user: bool,
}

impl SaveError {
    pub fn should_notify_user(&self) -> bool {
        self.notify_user
    }
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.source, formatter)
    }
}

impl std::error::Error for SaveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

struct LoadedState {
    state: AppState,
    persistence_enabled: bool,
    needs_write: bool,
}

#[derive(Deserialize)]
struct SchemaVersionProbe {
    #[serde(default = "legacy_schema_version_u64")]
    schema_version: u64,
    codex_disconnected: Option<serde::de::IgnoredAny>,
}

/// A syntax-only JSON walk that records duplicate keys without constructing a
/// value. This deliberately imposes no settings-style number restrictions: it
/// exists solely to prevent serde's flattened maps from silently keeping only
/// the final value for an unknown duplicate key.
struct DuplicateKeyDetector<'a> {
    duplicate_found: &'a Cell<bool>,
}

impl<'de> DeserializeSeed<'de> for DuplicateKeyDetector<'_> {
    type Value = ();

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_any(DuplicateKeyVisitor {
            duplicate_found: self.duplicate_found,
        })
    }
}

struct DuplicateKeyVisitor<'a> {
    duplicate_found: &'a Cell<bool>,
}

impl<'de> Visitor<'de> for DuplicateKeyVisitor<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_bool<E>(self, _value: bool) -> Result<Self::Value, E> {
        Ok(())
    }

    fn visit_i64<E>(self, _value: i64) -> Result<Self::Value, E> {
        Ok(())
    }

    fn visit_u64<E>(self, _value: u64) -> Result<Self::Value, E> {
        Ok(())
    }

    fn visit_f64<E>(self, _value: f64) -> Result<Self::Value, E> {
        Ok(())
    }

    fn visit_str<E>(self, _value: &str) -> Result<Self::Value, E> {
        Ok(())
    }

    fn visit_string<E>(self, _value: String) -> Result<Self::Value, E> {
        Ok(())
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(())
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(())
    }

    fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        while sequence
            .next_element_seed(DuplicateKeyDetector {
                duplicate_found: self.duplicate_found,
            })?
            .is_some()
        {}
        Ok(())
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut keys = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key) {
                self.duplicate_found.set(true);
            }
            map.next_value_seed(DuplicateKeyDetector {
                duplicate_found: self.duplicate_found,
            })?;
        }
        Ok(())
    }
}

fn json_has_duplicate_keys(bytes: &[u8]) -> Result<bool, serde_json::Error> {
    let duplicate_found = Cell::new(false);
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    DuplicateKeyDetector {
        duplicate_found: &duplicate_found,
    }
    .deserialize(&mut deserializer)?;
    deserializer.end()?;
    Ok(duplicate_found.get())
}

struct StateFile {
    content: Vec<u8>,
    mode: u32,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

#[cfg(unix)]
struct StateDirectory {
    directory: fs::File,
}

#[cfg(not(unix))]
struct StateDirectory {
    path: PathBuf,
}

#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DataDirIdentity {
    device: u64,
    inode: u64,
}

impl StateManager {
    pub fn new() -> Self {
        let data_dir = dirs::home_dir().unwrap_or_default().join(".breather");
        Self::with_data_dir(data_dir)
    }

    pub fn with_data_dir(data_dir: PathBuf) -> Self {
        Self {
            state: Mutex::new(AppState::default()),
            data_dir,
            state_directory: Mutex::new(None),
            persistence_enabled: AtomicBool::new(false),
            dirty: AtomicBool::new(false),
            save_failure_reported: AtomicBool::new(false),
            monitoring_generation: AtomicU64::new(0),
            codex_connection: Mutex::default(),
        }
    }

    /// Claim state persistence after this process has successfully bound the
    /// HTTP listener. State is loaded at claim time so a waiting process can
    /// never later save a stale snapshot.
    pub fn activate_persistence(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        if self.persistence_enabled.load(Ordering::Acquire) {
            return self.state_directory.lock().unwrap().is_some();
        }

        let directory = match StateDirectory::open(&self.data_dir) {
            Ok(directory) => directory,
            Err(error) => {
                log::warn!("state directory is unsafe or unavailable: {error}");
                state.codex_recovery_required = true;
                return false;
            }
        };
        let loaded = Self::load_from_directory(&directory);
        *state = loaded.state;
        if loaded.persistence_enabled {
            // Missing, quarantined, or safely normalized state is
            // materialized on the next save. An unchanged valid file stays
            // clean, which also avoids rewriting future-version fields merely
            // because the app started.
            self.dirty.store(loaded.needs_write, Ordering::Release);
            *self.state_directory.lock().unwrap() = Some(directory);
            self.persistence_enabled.store(true, Ordering::Release);
            true
        } else {
            // A newer file may parse but its consent semantics are unknown.
            state.codex_recovery_required = true;
            state.monitoring_enabled = false;
            state.monitoring_configured = false;
            false
        }
    }

    fn load_from_directory(directory: &StateDirectory) -> LoadedState {
        Self::load_from_directory_with_quarantine(directory, |directory, state_file| {
            directory.quarantine_corrupt_state(state_file)
        })
    }

    fn load_from_directory_with_quarantine<F>(
        directory: &StateDirectory,
        quarantine: F,
    ) -> LoadedState
    where
        F: FnOnce(&StateDirectory, &StateFile) -> bool,
    {
        match directory.read_state() {
            Ok(Some(state_file)) => {
                if json_has_duplicate_keys(&state_file.content).is_ok_and(|found| found) {
                    // A duplicate can be an unknown future field, including a
                    // value nested inside a flattened map. Deserializing it
                    // would silently keep one value and a later save would
                    // destroy the other. Leave the exact file in place and
                    // make this process read-only instead.
                    log::warn!("state contains duplicate JSON object keys; writes are disabled");
                    return LoadedState {
                        state: AppState::default(),
                        persistence_enabled: false,
                        needs_write: false,
                    };
                }

                let probe = serde_json::from_slice::<SchemaVersionProbe>(&state_file.content);
                if probe
                    .as_ref()
                    .is_ok_and(|probe| probe.schema_version > u64::from(CURRENT_SCHEMA_VERSION))
                {
                    // Probe the version independently of the current schema:
                    // a future file may intentionally change a known field's
                    // type and therefore be impossible for AppState to parse.
                    // It still must remain completely untouched on disk.
                    let state = serde_json::from_slice::<AppState>(&state_file.content)
                        .unwrap_or_else(|_| AppState::default());
                    return LoadedState {
                        state,
                        persistence_enabled: false,
                        needs_write: false,
                    };
                }

                if let Ok(mut state) = serde_json::from_slice::<AppState>(&state_file.content) {
                    // Every Codex build persisted this choice. Missing is not
                    // the same as false, even in a syntactically valid file.
                    let missing_intent = state.monitoring_provider == MonitoringProvider::Codex
                        && !probe.is_ok_and(|probe| probe.codex_disconnected.is_some());
                    state.codex_recovery_required |= missing_intent;
                    if let Ok(changed) = normalize_loaded_state(&mut state) {
                        return LoadedState {
                            state,
                            persistence_enabled: true,
                            needs_write: changed || missing_intent,
                        };
                    }
                }

                let persistence_enabled = quarantine(directory, &state_file);
                LoadedState {
                    state: AppState {
                        codex_recovery_required: true,
                        ..AppState::default()
                    },
                    persistence_enabled,
                    needs_write: persistence_enabled,
                }
            }
            Ok(None) => LoadedState {
                state: AppState::default(),
                persistence_enabled: true,
                needs_write: true,
            },
            Err(_) => LoadedState {
                state: AppState::default(),
                persistence_enabled: false,
                needs_write: false,
            },
        }
    }

    pub fn save(&self) -> Result<SaveStatus, SaveError> {
        let state = self.state.lock().unwrap();
        self.save_locked(&state)
    }

    fn save_locked(&self, state: &AppState) -> Result<SaveStatus, SaveError> {
        if !self.persistence_enabled.load(Ordering::Acquire) {
            return Ok(SaveStatus::Disabled);
        }
        if !self.dirty.load(Ordering::Acquire) {
            return Ok(SaveStatus::Unchanged);
        }
        let result = self
            .state_directory
            .lock()
            .unwrap()
            .as_ref()
            .ok_or_else(|| io::Error::other("state directory handle is unavailable"))
            .and_then(|directory| {
                serde_json::to_vec_pretty(state)
                    .map_err(io::Error::other)
                    .and_then(|json| directory.atomic_write_state(&json))
            });
        if let Err(source) = result {
            let notify_user = self
                .save_failure_reported
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok();
            return Err(SaveError {
                source,
                notify_user,
            });
        }
        self.dirty.store(false, Ordering::Release);
        self.save_failure_reported.store(false, Ordering::Release);
        Ok(SaveStatus::Saved)
    }

    pub(crate) fn monitoring_generation(&self) -> u64 {
        self.monitoring_generation.load(Ordering::Acquire)
    }

    /// Check consent at the actual OS dispatch boundary, not when the worker
    /// was queued. Pause uses this same mutex, so it either cancels dispatch
    /// or completes after submission. The callback must not reenter state or
    /// wait for user interaction. Already delivered OS banners are unaffected.
    pub(crate) fn dispatch_if_monitoring<F>(&self, generation: u64, dispatch: F) -> bool
    where
        F: FnOnce(),
    {
        let state = self.state.lock().unwrap();
        if self.monitoring_generation() != generation
            || !state.monitoring_enabled
            || state.selected_provider_disconnected()
        {
            return false;
        }
        dispatch();
        true
    }

    /// Runtime ingestion gate backed by the same mutex as event mutation.
    /// This closes the Pause race where an HTTP request could observe an old
    /// atomic flag, wait for the state lock, and otherwise record after Pause
    /// had already completed.
    #[cfg(test)]
    pub fn record_event_when_enabled(
        &self,
        kind: ActivityEventKind,
        source_id: Option<&str>,
        turn_id: Option<&str>,
    ) -> Option<EventOutcome> {
        let mut state = self.state.lock().unwrap();
        if !state.monitoring_enabled || state.selected_provider_disconnected() {
            return None;
        }
        let now = now_ms();
        Some(self.record_event_locked(&mut state, kind, source_id, turn_id, now))
    }

    pub fn record_provider_event_when_enabled(
        &self,
        provider: MonitoringProvider,
        kind: ActivityEventKind,
        source_id: Option<&str>,
        turn_id: Option<&str>,
    ) -> Option<EventOutcome> {
        let mut state = self.state.lock().unwrap();
        if state.monitoring_provider != provider
            || !state.monitoring_enabled
            || state.selected_provider_disconnected()
        {
            return None;
        }
        Some(self.record_event_locked(&mut state, kind, source_id, turn_id, now_ms()))
    }

    /// Called only after the local server authenticates a valid Codex event.
    /// Returns true only on the transition to a verified connection. While
    /// paused, no pending IDs or terminal receipts enter the activity ledger.
    pub(crate) fn observe_codex_signal(
        &self,
        kind: ActivityEventKind,
        source_id: &str,
        turn_id: Option<&str>,
    ) -> bool {
        let state = self.state.lock().unwrap();
        if state.codex_disconnected || state.codex_recovery_required {
            return false;
        }
        let mut connection = self.codex_connection.lock().unwrap();
        connection.last_signal_at = Some(now_ms());
        if connection.verified {
            return false;
        }
        if kind == ActivityEventKind::SessionEnd {
            connection.pending.retain(|(source, _)| source != source_id);
            return false;
        }
        let Some(turn_id) = turn_id else { return false };
        let index = connection
            .pending
            .iter()
            .position(|(source, turn)| source == source_id && turn == turn_id);
        match (kind, index) {
            (ActivityEventKind::UserPromptSubmit, None) => {
                if connection.pending.len() == MAX_IN_FLIGHT {
                    connection.pending.remove(0);
                }
                connection
                    .pending
                    .push((source_id.to_owned(), turn_id.to_owned()));
            }
            (ActivityEventKind::Interrupt, Some(index)) => {
                connection.pending.remove(index);
            }
            (ActivityEventKind::Stop, Some(_)) => {
                connection.pending.clear();
                connection.verified = true;
                return true;
            }
            _ => {}
        }
        false
    }

    pub fn codex_signal_at(&self) -> Option<i64> {
        self.codex_connection.lock().unwrap().last_signal_at
    }

    pub fn codex_connection_verified(&self) -> bool {
        self.codex_connection.lock().unwrap().verified
    }

    pub fn reset_codex_signal(&self) {
        *self.codex_connection.lock().unwrap() = CodexConnection::default();
    }

    #[cfg(test)]
    pub(crate) fn record_event_at(
        &self,
        kind: ActivityEventKind,
        source_id: Option<&str>,
        turn_id: Option<&str>,
        now: i64,
    ) -> EventOutcome {
        let mut state = self.state.lock().unwrap();
        self.record_event_locked(&mut state, kind, source_id, turn_id, now)
    }

    fn record_event_locked(
        &self,
        state: &mut AppState,
        kind: ActivityEventKind,
        source_id: Option<&str>,
        turn_id: Option<&str>,
        now: i64,
    ) -> EventOutcome {
        if !is_supported_timestamp(now) {
            return EventOutcome::ignored();
        }
        ensure_today_date(state, now);

        let mut changed = expire_stale_turns(state, now);
        let previous_receipts = state.recent_terminal_receipts.len();
        state.recent_terminal_receipts.retain(|receipt| {
            now.checked_sub(receipt.received_at)
                .is_some_and(|elapsed| (0..=MAX_TURN_MS).contains(&elapsed))
        });
        changed |= previous_receipts != state.recent_terminal_receipts.len();
        if event_was_seen(state, kind, source_id, turn_id, now) {
            if changed {
                self.dirty.store(true, Ordering::Release);
            }
            return EventOutcome::ignored();
        }

        match kind {
            ActivityEventKind::UserPromptSubmit => {
                let mut previous_summary = None;
                let should_reset = state
                    .current_session
                    .as_ref()
                    .is_some_and(|session| session_timeline_is_invalid_at(session, now));
                let should_close = should_reset
                    || state
                        .current_session
                        .as_ref()
                        .and_then(|session| {
                            if session.in_flight.is_empty() {
                                session.last_all_idle_at
                            } else {
                                None
                            }
                        })
                        .is_some_and(|idle_at| elapsed_at_least(now, idle_at, STALE_MS));
                if should_close {
                    previous_summary = close_session(state);
                }

                let is_new_session = state.current_session.is_none();
                if is_new_session {
                    state.current_session = Some(new_session(now));
                }

                let was_idle = state
                    .current_session
                    .as_ref()
                    .is_some_and(|session| session.in_flight.is_empty());
                if was_idle {
                    let idle_at = state
                        .current_session
                        .as_ref()
                        .and_then(|session| session.last_all_idle_at);
                    let inactive_since = state.monitoring_inactive_since.take();
                    if let Some(inactive_since) = inactive_since {
                        if !is_new_session {
                            reconcile_explicit_inactive_gap(state, idle_at, inactive_since, now);
                        }
                    } else if let Some(idle_at) = idle_at {
                        let gap = bounded_elapsed_ms(idle_at, now);
                        if gap >= RESTORATIVE_BREAK_MS {
                            if let Some(session) = state.current_session.as_mut() {
                                session.continuous_active_ms = 0;
                                session.last_break_duration_ms = Some(gap);
                                session.suppress_reminders_until_idle = true;
                            }
                        } else if gap > 0 {
                            credit_active_interval(state, idle_at, now);
                        }
                    }
                }

                if let Some(session) = state.current_session.as_mut() {
                    session.capped_turn = None;
                    if session.in_flight.is_empty() {
                        session.active_segment_started_at = Some(now);
                    }
                    session.in_flight.push(InFlightTurn {
                        source_id: source_id.map(str::to_owned),
                        turn_id: turn_id.map(str::to_owned),
                        started_at: now,
                        extra: serde_json::Map::new(),
                    });
                    if session.in_flight.len() > MAX_IN_FLIGHT {
                        let excess = session.in_flight.len() - MAX_IN_FLIGHT;
                        session.in_flight.drain(..excess);
                    }
                    session.interaction_count = session.interaction_count.saturating_add(1);
                    session.recent_interactions.push(now);
                    if session.recent_interactions.len() > MAX_RECENT {
                        let excess = session.recent_interactions.len() - MAX_RECENT;
                        session.recent_interactions.drain(..excess);
                    }
                    push_event_receipt(session, kind, source_id, turn_id, now);
                }
                self.dirty.store(true, Ordering::Release);
                EventOutcome {
                    accepted: true,
                    is_new_session,
                    previous_summary,
                    should_check_fatigue: false,
                }
            }
            ActivityEventKind::Stop
            | ActivityEventKind::Interrupt
            | ActivityEventKind::SessionEnd => {
                if kind == ActivityEventKind::SessionEnd && source_id.is_none() {
                    return EventOutcome::ignored();
                }
                push_terminal_receipt(state, kind, source_id, turn_id, now);
                if state.current_session.is_none() {
                    self.dirty.store(true, Ordering::Release);
                    return EventOutcome {
                        accepted: true,
                        ..EventOutcome::ignored()
                    };
                }

                let (matched, became_idle, segment_start, suppress, ended_turns) = {
                    let session = state.current_session.as_mut().unwrap();
                    let mut ended_turns = Vec::new();
                    if kind == ActivityEventKind::SessionEnd {
                        session.in_flight.retain(|turn| {
                            if turn.source_id.as_deref() == source_id {
                                ended_turns.push(turn.clone());
                                false
                            } else {
                                true
                            }
                        });
                    } else if let Some(index) = matching_turn_index(session, source_id, turn_id) {
                        ended_turns.push(session.in_flight.remove(index));
                    }
                    let matched = !ended_turns.is_empty();
                    let became_idle = matched && session.in_flight.is_empty();
                    let capped = session.capped_turn.as_ref().is_some_and(|turn| {
                        turn.source_id.as_deref() == source_id
                            && (kind == ActivityEventKind::SessionEnd
                                || turn.turn_id.as_deref() == turn_id)
                    });
                    if capped {
                        session.capped_turn = None;
                    }
                    let segment_start = became_idle
                        .then(|| session.active_segment_started_at.take())
                        .flatten();
                    // Expiry has cleared first-batch grace. Don't use a late
                    // completion to bypass the usual check-in boundary.
                    let suppress = session.suppress_reminders_until_idle || capped;
                    if kind == ActivityEventKind::Stop {
                        push_event_receipt(session, kind, source_id, turn_id, now);
                    }
                    (
                        matched || capped,
                        became_idle,
                        segment_start,
                        suppress,
                        ended_turns,
                    )
                };

                if kind == ActivityEventKind::SessionEnd {
                    for turn in ended_turns {
                        push_terminal_receipt(
                            state,
                            kind,
                            turn.source_id.as_deref(),
                            turn.turn_id.as_deref(),
                            now,
                        );
                    }
                }

                if let Some(start) = segment_start {
                    credit_active_interval(state, start, now);
                }
                if became_idle {
                    if let Some(session) = state.current_session.as_mut() {
                        session.last_all_idle_at = Some(now);
                        session.suppress_reminders_until_idle = false;
                    }
                }

                let grace_has_reached_baseline =
                    state.current_session.as_ref().is_some_and(|session| {
                        projected_continuous_active_ms(session, now)
                            >= session.check_in_boundary_ms(state.intensity)
                    });

                self.dirty.store(true, Ordering::Release);
                EventOutcome {
                    accepted: true,
                    is_new_session: false,
                    previous_summary: None,
                    // Only a Stop that matches an accepted Submit can earn a
                    // reminder check. Late, duplicate, or pre-restart Stops
                    // must not interrupt someone who is already resting.
                    // Overlapping projects cannot extend first-batch grace
                    // beyond the check-in boundary.
                    should_check_fatigue: kind == ActivityEventKind::Stop
                        && matched
                        && (!suppress || grace_has_reached_baseline),
                }
            }
        }
    }

    /// Compatibility shim for internal callers and older tests. New runtime
    /// code should send the two explicit lifecycle events instead.
    #[cfg(test)]
    pub fn record_interaction(&self) -> (bool, Option<SessionSummary>) {
        let id = NEXT_LEGACY_EVENT_ID.fetch_add(1, Ordering::Relaxed);
        let turn_id = format!("legacy-{id}");
        let now = now_ms();
        let submitted = self.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("legacy"),
            Some(&turn_id),
            now,
        );
        let _ = self.record_event_at(ActivityEventKind::Stop, Some("legacy"), Some(&turn_id), now);
        (submitted.is_new_session, submitted.previous_summary)
    }

    pub fn get_stats(&self) -> Option<SessionStats> {
        let state = self.state.lock().unwrap();
        let session = state.current_session.as_ref()?;
        let now = now_ms();

        let active_ms = projected_active_ms(session, now);
        let duration_min = duration_minutes_from_ms(active_ms);
        let today_active_ms = projected_today_active_ms(&state, now);
        let closed_today_sessions = if state.today.date == date_str_at(now) {
            state.today.sessions
        } else {
            0
        };
        let current_counts_today = u32::from(session_has_activity_today(session, now));

        Some(SessionStats {
            duration_minutes: duration_min,
            interaction_count: session.interaction_count,
            today_total_minutes: duration_minutes_from_ms(today_active_ms),
            today_sessions: closed_today_sessions.saturating_add(current_counts_today),
            intensity: state.intensity,
        })
    }

    /// Today's credited active minutes. Parallel Claude turns share one global
    /// interval, and restorative idle gaps are excluded.
    pub fn get_today_total(&self) -> u32 {
        let state = self.state.lock().unwrap();
        duration_minutes_from_ms(projected_today_active_ms(&state, now_ms()))
    }

    pub fn monitoring_preference(&self) -> MonitoringPreference {
        let state = self.state.lock().unwrap();
        MonitoringPreference {
            provider: state.monitoring_provider,
            configured: state.monitoring_configured,
            enabled: state.monitoring_enabled,
            disconnected: state.selected_provider_disconnected(),
        }
    }

    pub fn persistence_health(&self) -> PersistenceHealth {
        PersistenceHealth {
            enabled: self.persistence_enabled.load(Ordering::Acquire),
            write_pending: self.dirty.load(Ordering::Acquire),
            recent_failure: self.save_failure_reported.load(Ordering::Acquire),
        }
    }

    pub fn codex_auto_setup_allowed(&self) -> bool {
        self.persistence_enabled.load(Ordering::Acquire)
            && !self.state.lock().unwrap().codex_recovery_required
    }

    /// Check if the current session has gone stale. If so, close it and return summary.
    pub fn check_and_close_stale(&self) -> Option<SessionSummary> {
        let mut state = self.state.lock().unwrap();
        let now = now_ms();
        let mut changed = expire_stale_turns(&mut state, now);
        let should_close = state
            .current_session
            .as_ref()
            .and_then(|session| {
                if session.in_flight.is_empty() {
                    session.last_all_idle_at
                } else {
                    None
                }
            })
            .is_some_and(|idle_at| elapsed_at_least(now, idle_at, STALE_MS));
        let summary = should_close.then(|| close_session(&mut state)).flatten();
        changed |= summary.is_some();
        if changed {
            self.dirty.store(true, Ordering::Release);
        }
        summary
    }

    /// Gracefully close the current session (e.g. on app quit).
    pub fn close_current_session(&self) {
        let mut state = self.state.lock().unwrap();
        let now = now_ms();
        let mut changed = finalize_active_segment(&mut state, now);
        changed |= close_session(&mut state).is_some();
        if changed {
            self.dirty.store(true, Ordering::Release);
        }
    }

    #[cfg(test)]
    pub fn set_intensity(&self, level: u8) {
        let mut state = self.state.lock().unwrap();
        let level = level.clamp(1, 100);
        if state.intensity != level {
            state.intensity = level;
            self.dirty.store(true, Ordering::Release);
        }
    }

    /// Persist an intensity change as one transaction. If the write cannot be
    /// completed, restore the previous value before exposing state again. The
    /// restored snapshot stays dirty so a retry can reconcile even a write
    /// that failed after its atomic rename but before the directory sync.
    pub fn set_intensity_and_save(&self, level: u8) -> Result<SaveStatus, SaveError> {
        let mut state = self.state.lock().unwrap();
        let previous_intensity = state.intensity;
        let level = level.clamp(1, 100);
        let changed = previous_intensity != level;
        if changed {
            state.intensity = level;
            self.dirty.store(true, Ordering::Release);
        }

        let result = self.save_locked(&state);
        if matches!(&result, Ok(SaveStatus::Disabled) | Err(_)) && changed {
            state.intensity = previous_intensity;
            self.dirty.store(true, Ordering::Release);
        }
        result
    }

    /// Persist the explicit monitoring preference as one transaction. Start
    /// permanently records that onboarding was completed; pausing later does
    /// not send the user back through onboarding. Start rolls back if it cannot
    /// be made durable. Pause fails closed: it remains effective in this
    /// process and dirty for retry even when its disk write fails.
    pub fn set_monitoring_enabled_and_save(&self, enabled: bool) -> Result<SaveStatus, SaveError> {
        self.set_monitoring_enabled_and_save_at(enabled, now_ms())
    }

    fn set_monitoring_enabled_and_save_at(
        &self,
        enabled: bool,
        now: i64,
    ) -> Result<SaveStatus, SaveError> {
        let mut state = self.state.lock().unwrap();
        let previous = state.clone();

        if enabled {
            state.monitoring_configured = true;
            match state.monitoring_provider {
                MonitoringProvider::Claude => state.claude_disconnected = false,
                MonitoringProvider::Codex => state.codex_disconnected = false,
            }
        }
        state.monitoring_enabled = enabled;
        let mut changed = state.monitoring_configured != previous.monitoring_configured
            || state.monitoring_enabled != previous.monitoring_enabled
            || state.claude_disconnected != previous.claude_disconnected
            || state.codex_disconnected != previous.codex_disconnected;
        if !enabled {
            self.monitoring_generation.fetch_add(1, Ordering::AcqRel);
            // Pause is a real tracking boundary. Settle the global active
            // interval now and forget outstanding turns so a late Stop cannot
            // make time continue growing or claim a reminder after consent was
            // withdrawn.
            changed |= begin_monitoring_inactive_period(&mut state, now);
        }
        if changed {
            self.dirty.store(true, Ordering::Release);
        }

        let result = self.save_locked(&state);
        if enabled && matches!(&result, Ok(SaveStatus::Disabled) | Err(_)) && changed {
            *state = previous;
            self.dirty.store(true, Ordering::Release);
        }
        result
    }

    /// Persist the user's Claude connection intent. Disconnect also pauses
    /// monitoring at the same durable boundary and settles any active turn.
    /// If the Disconnect intent cannot be saved, the current run still falls
    /// back to Pause, but does not claim Claude was disconnected because its
    /// hooks have not been removed. Clearing Disconnect also rolls back unless
    /// durable, and never starts monitoring without an explicit Resume/Start.
    #[cfg(test)]
    pub fn set_claude_disconnected_and_save(
        &self,
        disconnected: bool,
    ) -> Result<SaveStatus, SaveError> {
        self.set_claude_disconnected_and_save_at(disconnected, now_ms())
    }

    #[cfg(test)]
    fn set_claude_disconnected_and_save_at(
        &self,
        disconnected: bool,
        now: i64,
    ) -> Result<SaveStatus, SaveError> {
        self.set_provider_disconnected_and_save_at(MonitoringProvider::Claude, disconnected, now)
    }

    pub fn set_codex_disconnected_and_save(
        &self,
        disconnected: bool,
    ) -> Result<SaveStatus, SaveError> {
        self.set_provider_disconnected_and_save_at(
            MonitoringProvider::Codex,
            disconnected,
            now_ms(),
        )
    }

    /// Select Codex without interpreting any old Claude consent as permission
    /// to start a different integration. Migration fails closed in memory even
    /// if local persistence needs repair.
    pub fn activate_codex_and_save(&self) -> Result<SaveStatus, SaveError> {
        let mut state = self.state.lock().unwrap();
        if state.monitoring_provider != MonitoringProvider::Codex {
            self.monitoring_generation.fetch_add(1, Ordering::AcqRel);
            begin_monitoring_inactive_period(&mut state, now_ms());
            state.monitoring_provider = MonitoringProvider::Codex;
            state.monitoring_configured = false;
            state.monitoring_enabled = false;
            self.reset_codex_signal();
            self.dirty.store(true, Ordering::Release);
        }
        self.save_locked(&state)
    }

    fn set_provider_disconnected_and_save_at(
        &self,
        provider: MonitoringProvider,
        disconnected: bool,
        now: i64,
    ) -> Result<SaveStatus, SaveError> {
        let mut state = self.state.lock().unwrap();
        let previous = state.clone();

        match provider {
            MonitoringProvider::Claude => state.claude_disconnected = disconnected,
            MonitoringProvider::Codex => {
                state.codex_disconnected = disconnected;
                state.codex_recovery_required = false;
            }
        }
        let mut changed = state.claude_disconnected != previous.claude_disconnected
            || state.codex_disconnected != previous.codex_disconnected
            || state.codex_recovery_required != previous.codex_recovery_required;
        if disconnected {
            self.monitoring_generation.fetch_add(1, Ordering::AcqRel);
            state.monitoring_enabled = false;
            changed |= state.monitoring_enabled != previous.monitoring_enabled;
            changed |= begin_monitoring_inactive_period(&mut state, now);
        }
        if changed {
            self.dirty.store(true, Ordering::Release);
        }

        let result = self.save_locked(&state);
        if matches!(&result, Ok(SaveStatus::Disabled) | Err(_)) && changed {
            if disconnected {
                // Hook removal happens only after this transaction succeeds.
                // Preserve the fail-closed Pause boundary, but restore the
                // prior connection truth so a failed command cannot report a
                // Disconnect that never happened.
                state.claude_disconnected = previous.claude_disconnected;
                state.codex_disconnected = previous.codex_disconnected;
                state.codex_recovery_required = previous.codex_recovery_required;
            } else {
                *state = previous;
            }
            self.dirty.store(true, Ordering::Release);
        }
        result
    }

    /// Delete Breather's activity history without changing reminder strength,
    /// onboarding, monitoring preference, schema metadata, or future fields.
    /// The deletion is only exposed after the replacement state is durable.
    pub fn clear_activity_and_save(&self) -> Result<SaveStatus, SaveError> {
        let mut state = self.state.lock().unwrap();
        let previous = state.clone();

        state.current_session = None;
        state.monitoring_inactive_since = None;
        state.today = DayState {
            extra: previous.today.extra.clone(),
            ..DayState::default()
        };
        state.last_session_summary = None;
        state.history.clear();
        state.recent_terminal_receipts.clear();
        self.dirty.store(true, Ordering::Release);

        let result = self.save_locked(&state);
        if matches!(&result, Ok(SaveStatus::Disabled) | Err(_)) {
            *state = previous;
            self.dirty.store(true, Ordering::Release);
        } else {
            self.monitoring_generation.fetch_add(1, Ordering::AcqRel);
        }
        result
    }

    pub(crate) fn mark_dirty(&self) {
        self.dirty.store(true, Ordering::Release);
    }
}

fn new_session(now: i64) -> SessionState {
    SessionState {
        start_time: now,
        suppress_reminders_until_idle: true,
        ..SessionState::default()
    }
}

fn session_timeline_is_invalid_at(session: &SessionState, now: i64) -> bool {
    !is_supported_timestamp(session.start_time)
        || session.start_time > now
        || session
            .last_all_idle_at
            .is_some_and(|timestamp| !is_supported_timestamp(timestamp) || timestamp > now)
        || session
            .active_segment_started_at
            .is_some_and(|timestamp| !is_supported_timestamp(timestamp) || timestamp > now)
        || session
            .recent_interactions
            .iter()
            .any(|timestamp| !is_supported_timestamp(*timestamp) || *timestamp > now)
        || session
            .in_flight
            .iter()
            .any(|turn| !is_supported_timestamp(turn.started_at) || turn.started_at > now)
}

fn event_was_seen(
    state: &AppState,
    kind: ActivityEventKind,
    source_id: Option<&str>,
    turn_id: Option<&str>,
    now: i64,
) -> bool {
    if let (Some(source_id), Some(turn_id)) = (source_id, turn_id) {
        if state.recent_terminal_receipts.iter().any(|receipt| {
            receipt.source_id.as_deref() == Some(source_id)
                && receipt.turn_id.as_deref() == Some(turn_id)
        }) {
            return true;
        }
    }
    let Some(session) = state.current_session.as_ref() else {
        return false;
    };

    if let Some(turn_id) = turn_id {
        return session.recent_event_receipts.iter().any(|receipt| {
            receipt.kind == kind
                && receipt.source_id.as_deref() == source_id
                && receipt.turn_id.as_deref() == Some(turn_id)
        });
    }

    // Older Claude Code builds can omit prompt_id. A source-scoped one-second
    // window catches immediate hook retries without merging unrelated unknown
    // sources or inventing project identity.
    let Some(source_id) = source_id else {
        return false;
    };
    session.recent_event_receipts.iter().rev().any(|receipt| {
        receipt.kind == kind
            && receipt.turn_id.is_none()
            && receipt.source_id.as_deref() == Some(source_id)
            && now
                .checked_sub(receipt.received_at)
                .is_some_and(|elapsed| (0..=FALLBACK_DEDUPE_MS).contains(&elapsed))
    })
}

fn push_terminal_receipt(
    state: &mut AppState,
    kind: ActivityEventKind,
    source_id: Option<&str>,
    turn_id: Option<&str>,
    now: i64,
) {
    if source_id.is_none() || turn_id.is_none() {
        return;
    }
    state.recent_terminal_receipts.push(EventReceipt {
        kind,
        source_id: source_id.map(str::to_owned),
        turn_id: turn_id.map(str::to_owned),
        received_at: now,
        extra: serde_json::Map::new(),
    });
    if state.recent_terminal_receipts.len() > MAX_EVENT_RECEIPTS {
        let excess = state.recent_terminal_receipts.len() - MAX_EVENT_RECEIPTS;
        state.recent_terminal_receipts.drain(..excess);
    }
}

fn push_event_receipt(
    session: &mut SessionState,
    kind: ActivityEventKind,
    source_id: Option<&str>,
    turn_id: Option<&str>,
    now: i64,
) {
    session.recent_event_receipts.push(EventReceipt {
        kind,
        source_id: source_id.map(str::to_owned),
        turn_id: turn_id.map(str::to_owned),
        received_at: now,
        extra: serde_json::Map::new(),
    });
    if session.recent_event_receipts.len() > MAX_EVENT_RECEIPTS {
        let excess = session.recent_event_receipts.len() - MAX_EVENT_RECEIPTS;
        session.recent_event_receipts.drain(..excess);
    }
}

fn matching_turn_index(
    session: &SessionState,
    source_id: Option<&str>,
    turn_id: Option<&str>,
) -> Option<usize> {
    if let Some(turn_id) = turn_id {
        return session.in_flight.iter().position(|turn| {
            turn.source_id.as_deref() == source_id && turn.turn_id.as_deref() == Some(turn_id)
        });
    }
    if let Some(source_id) = source_id {
        return session
            .in_flight
            .iter()
            .position(|turn| turn.source_id.as_deref() == Some(source_id));
    }
    (session.in_flight.len() == 1).then_some(0)
}

/// Expire turns whose Stop was lost. Time is credited only once for the union
/// of all concurrent turns, never once per project or window.
fn expire_stale_turns(state: &mut AppState, now: i64) -> bool {
    let Some(session) = state.current_session.as_mut() else {
        return false;
    };
    if session.in_flight.is_empty() {
        if session
            .last_all_idle_at
            .is_none_or(|idle| !(0..RESTORATIVE_BREAK_MS).contains(&now.saturating_sub(idle)))
        {
            session.capped_turn = None;
        }
        return false;
    }

    let mut last_turn = None;
    session.in_flight.retain(|turn| {
        let deadline = turn.started_at.saturating_add(MAX_TURN_MS);
        if elapsed_at_least(now, deadline, 0) {
            if last_turn
                .as_ref()
                .is_none_or(|prev: &InFlightTurn| prev.started_at <= turn.started_at)
            {
                last_turn = Some(turn.clone());
            }
            false
        } else {
            true
        }
    });
    let Some(last_turn) = last_turn else {
        return false;
    };

    if session.in_flight.is_empty() {
        let expired_at = last_turn.started_at.saturating_add(MAX_TURN_MS);
        let segment_start = session.active_segment_started_at.take();
        if let Some(start) = segment_start {
            credit_active_interval(state, start, expired_at.min(now));
        }
        if let Some(session) = state.current_session.as_mut() {
            session.last_all_idle_at = Some(expired_at.min(now));
            session.capped_turn = (last_turn.source_id.is_some()
                && last_turn.turn_id.is_some()
                && now.saturating_sub(expired_at) < RESTORATIVE_BREAK_MS)
                .then_some(last_turn);
            session.suppress_reminders_until_idle = false;
        }
    }
    true
}

fn finalize_active_segment(state: &mut AppState, now: i64) -> bool {
    let Some(session) = state.current_session.as_ref() else {
        return false;
    };
    if session.active_segment_started_at.is_none() && session.in_flight.is_empty() {
        return false;
    }
    let start = session.active_segment_started_at;
    let end = projected_segment_end(session, now).unwrap_or(now);
    if let Some(start) = start {
        credit_active_interval(state, start, end);
    }
    if let Some(session) = state.current_session.as_mut() {
        session.active_segment_started_at = None;
        session.in_flight.clear();
        session.last_all_idle_at = Some(end);
        session.suppress_reminders_until_idle = false;
    }
    true
}

/// Establish one explicit non-tracking boundary. Repeated Pause/Disconnect
/// operations keep the earliest boundary until activity actually resumes.
fn begin_monitoring_inactive_period(state: &mut AppState, now: i64) -> bool {
    if let Some(session) = state.current_session.as_mut() {
        session.capped_turn = None;
    }
    let mut changed = finalize_active_segment(state, now);
    if state.current_session.is_some() && state.monitoring_inactive_since.is_none() {
        state.monitoring_inactive_since = Some(now);
        changed = true;
    }
    changed
}

/// Reconcile the idle span around an explicit Pause/Disconnect. A short
/// disabled interval is excluded from work time without being mistaken for a
/// restorative break. The existing >=5 minute rule still applies to the full
/// uninterrupted idle span, including any natural idle immediately before the
/// explicit boundary.
fn reconcile_explicit_inactive_gap(
    state: &mut AppState,
    idle_at: Option<i64>,
    inactive_since: i64,
    now: i64,
) {
    let break_start = idle_at
        .filter(|idle_at| *idle_at <= inactive_since)
        .unwrap_or(inactive_since);
    let gap = bounded_elapsed_ms(break_start, now);
    if gap >= RESTORATIVE_BREAK_MS {
        if let Some(session) = state.current_session.as_mut() {
            session.continuous_active_ms = 0;
            session.last_break_duration_ms = Some(gap);
            session.suppress_reminders_until_idle = true;
        }
    } else if let Some(idle_at) = idle_at.filter(|idle_at| *idle_at < inactive_since) {
        // Only the natural idle portion before Pause remains part of the
        // active-work model. Time after the explicit boundary is never added.
        credit_active_interval(state, idle_at, inactive_since.min(now));
    }
}

fn projected_segment_end(session: &SessionState, now: i64) -> Option<i64> {
    let start = session.active_segment_started_at?;
    let latest_deadline = session
        .in_flight
        .iter()
        .map(|turn| turn.started_at.saturating_add(MAX_TURN_MS))
        .max()
        .unwrap_or(start);
    Some(now.min(latest_deadline).max(start))
}

pub(crate) fn projected_active_ms(session: &SessionState, now: i64) -> u64 {
    let running = session
        .active_segment_started_at
        .zip(projected_segment_end(session, now))
        .map_or(0, |(start, end)| bounded_elapsed_ms(start, end) as u64);
    session.active_ms.saturating_add(running)
}

pub(crate) fn projected_continuous_active_ms(session: &SessionState, now: i64) -> u64 {
    if session.in_flight.is_empty()
        && session
            .last_all_idle_at
            .is_some_and(|idle_at| elapsed_at_least(now, idle_at, RESTORATIVE_BREAK_MS))
    {
        return 0;
    }
    let running = session
        .active_segment_started_at
        .zip(projected_segment_end(session, now))
        .map_or(0, |(start, end)| bounded_elapsed_ms(start, end) as u64);
    session.continuous_active_ms.saturating_add(running)
}

fn credit_active_interval(state: &mut AppState, start: i64, end: i64) {
    let elapsed = bounded_elapsed_ms(start, end) as u64;
    if elapsed == 0 {
        return;
    }
    if let Some(session) = state.current_session.as_mut() {
        session.active_ms = session.active_ms.saturating_add(elapsed);
        session.continuous_active_ms = session.continuous_active_ms.saturating_add(elapsed);
    }
    credit_today_interval(state, start, end);
}

fn credit_today_interval(state: &mut AppState, start: i64, end: i64) {
    ensure_today_date(state, end);
    let Some(day_start) = local_day_start_ms(end) else {
        return;
    };
    let today_elapsed = bounded_elapsed_ms(start.max(day_start), end) as u64;
    state.today.active_ms = state.today.active_ms.saturating_add(today_elapsed);
    state.today.total_minutes = duration_minutes_from_ms(state.today.active_ms);
}

pub(crate) fn projected_today_active_ms(state: &AppState, now: i64) -> u64 {
    let today = date_str_at(now);
    let stored = if state.today.date == today {
        state
            .today
            .active_ms
            .max(u64::from(state.today.total_minutes).saturating_mul(60_000))
    } else {
        0
    };
    let Some(session) = state.current_session.as_ref() else {
        return stored;
    };
    let Some(start) = session.active_segment_started_at else {
        return stored;
    };
    let Some(end) = projected_segment_end(session, now) else {
        return stored;
    };
    let Some(day_start) = local_day_start_ms(now) else {
        return stored;
    };
    stored.saturating_add(bounded_elapsed_ms(start.max(day_start), end) as u64)
}

fn session_has_activity_today(session: &SessionState, now: i64) -> bool {
    let Some(day_start) = local_day_start_ms(now) else {
        return false;
    };
    let running_today = session
        .active_segment_started_at
        .zip(projected_segment_end(session, now))
        .is_some_and(|(start, end)| end > day_start && end > start);
    running_today
        || session
            .last_all_idle_at
            .is_some_and(|idle_at| idle_at >= day_start && idle_at <= now)
        || session
            .recent_interactions
            .iter()
            .any(|timestamp| *timestamp >= day_start && *timestamp <= now)
}

fn ensure_today_date(state: &mut AppState, now: i64) {
    let date = date_str_at(now);
    if state.today.date == date {
        return;
    }
    let extra = std::mem::take(&mut state.today.extra);
    state.today = DayState {
        date,
        total_minutes: 0,
        active_ms: 0,
        sessions: 0,
        extra,
    };
}

fn date_str_at(timestamp_ms: i64) -> String {
    Local
        .timestamp_millis_opt(timestamp_ms)
        .single()
        .unwrap_or_else(Local::now)
        .format("%Y-%m-%d")
        .to_string()
}

fn local_day_start_ms(timestamp_ms: i64) -> Option<i64> {
    let date = Local
        .timestamp_millis_opt(timestamp_ms)
        .single()?
        .date_naive();
    let midnight = date.and_hms_opt(0, 0, 0)?;
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map(|date_time| date_time.timestamp_millis())
}

fn duration_minutes_from_ms(milliseconds: u64) -> u32 {
    u32::try_from(milliseconds / 60_000).unwrap_or(u32::MAX)
}

fn elapsed_at_least(end: i64, start: i64, threshold: i64) -> bool {
    end.checked_sub(start)
        .is_none_or(|elapsed| elapsed >= threshold && elapsed >= 0)
}

fn prepare_data_dir(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            validate_data_dir_metadata(&metadata)?;
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(path)?;
            // Opening the directory below with O_NOFOLLOW is the authoritative
            // post-creation check. This check gives clearer errors elsewhere.
            validate_data_dir_metadata(&fs::symlink_metadata(path)?)?;
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn validate_data_dir_metadata(metadata: &fs::Metadata) -> io::Result<()> {
    if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "state directory must be a real directory, not a symbolic link",
        ));
    }
    Ok(())
}

/// Largest interval treated as one plausible coding session. This is far
/// beyond the normal stale-session window, while preventing corrupt or
/// manually edited timestamps from turning into multi-billion-minute totals.
const MAX_SESSION_SPAN_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// Upper bound for a millisecond Unix timestamp (9999-12-31T23:59:59.999Z).
const MAX_SUPPORTED_TIMESTAMP_MS: i64 = 253_402_300_799_999;

fn is_supported_timestamp(value: i64) -> bool {
    (0..=MAX_SUPPORTED_TIMESTAMP_MS).contains(&value)
}

/// Normalize safe, backwards-compatible values after deserialization. Values
/// which cannot be interpreted safely cause the original file to be
/// quarantined instead of being partly rewritten.
fn normalize_loaded_state(state: &mut AppState) -> Result<bool, ()> {
    let mut changed = false;

    if state.schema_version < 2 {
        if state.current_session.as_ref().is_some_and(|session| {
            !is_supported_timestamp(session.start_time)
                || session
                    .recent_interactions
                    .iter()
                    .any(|timestamp| !is_supported_timestamp(*timestamp))
                || session
                    .last_reminder_time
                    .is_some_and(|timestamp| !is_supported_timestamp(timestamp))
        }) {
            return Err(());
        }

        // V1 measured the whole wall-clock span between completions. That
        // cannot be converted reliably into active time. Archive the transient
        // block with zero inferred minutes (preserving its count and unknown
        // fields), then let the next Submit start a clean V2 timeline.
        state.today.active_ms = u64::from(state.today.total_minutes).saturating_mul(60_000);
        if let Some(session) = state.current_session.take() {
            let end_time = session
                .recent_interactions
                .last()
                .copied()
                .unwrap_or(session.start_time)
                .max(session.start_time);
            let summary = SessionSummary {
                start_time: session.start_time,
                end_time,
                duration_minutes: 0,
                interaction_count: session.interaction_count,
                date: date_str_at(end_time),
                extra: session.extra,
            };
            state.last_session_summary = Some(summary.clone());
            state.history.push(summary);
            if state.history.len() > MAX_HISTORY {
                let excess = state.history.len() - MAX_HISTORY;
                state.history.drain(..excess);
            }
        }
        changed = true;
    }
    if state.schema_version < CURRENT_SCHEMA_VERSION {
        state.schema_version = CURRENT_SCHEMA_VERSION;
        changed = true;
    }

    let mirrored_minutes = duration_minutes_from_ms(state.today.active_ms);
    if state.today.total_minutes != mirrored_minutes {
        state.today.total_minutes = mirrored_minutes;
        changed = true;
    }

    let intensity = state.intensity.clamp(1, 100);
    if state.intensity != intensity {
        state.intensity = intensity;
        changed = true;
    }

    // Monitoring is opt-in. Contradictory or manually edited preferences are
    // normalized toward the safer non-recording state.
    if state.monitoring_enabled
        && (!state.monitoring_configured
            || state.selected_provider_disconnected()
            || state.codex_recovery_required)
    {
        state.monitoring_enabled = false;
        changed = true;
    }

    if state
        .monitoring_inactive_since
        .is_some_and(|timestamp| !is_supported_timestamp(timestamp))
    {
        return Err(());
    }
    if state.current_session.is_none() && state.monitoring_inactive_since.take().is_some() {
        changed = true;
    }

    if state.recent_terminal_receipts.iter().any(|receipt| {
        !is_supported_timestamp(receipt.received_at)
            || receipt.source_id.is_none()
            || receipt.turn_id.is_none()
            || receipt.kind == ActivityEventKind::UserPromptSubmit
    }) {
        return Err(());
    }
    if state.recent_terminal_receipts.len() > MAX_EVENT_RECEIPTS {
        let excess = state.recent_terminal_receipts.len() - MAX_EVENT_RECEIPTS;
        state.recent_terminal_receipts.drain(..excess);
        changed = true;
    }

    if let Some(session) = state.current_session.as_mut() {
        if !is_supported_timestamp(session.start_time)
            || session
                .recent_interactions
                .iter()
                .any(|timestamp| !is_supported_timestamp(*timestamp))
            || session
                .last_reminder_time
                .is_some_and(|timestamp| !is_supported_timestamp(timestamp))
            || session
                .reminder_cooldown_until
                .is_some_and(|timestamp| !is_supported_timestamp(timestamp))
            || session
                .active_segment_started_at
                .is_some_and(|timestamp| !is_supported_timestamp(timestamp))
            || session
                .last_all_idle_at
                .is_some_and(|timestamp| !is_supported_timestamp(timestamp))
            || session
                .in_flight
                .iter()
                .any(|turn| !is_supported_timestamp(turn.started_at))
            || session
                .recent_event_receipts
                .iter()
                .any(|receipt| !is_supported_timestamp(receipt.received_at))
            || session.active_ms > MAX_SESSION_SPAN_MS as u64
            || session.continuous_active_ms > session.active_ms
        {
            return Err(());
        }
        if session.recent_interactions.len() > MAX_RECENT {
            let excess = session.recent_interactions.len() - MAX_RECENT;
            session.recent_interactions.drain(..excess);
            changed = true;
        }
        if session.in_flight.len() > MAX_IN_FLIGHT {
            let excess = session.in_flight.len() - MAX_IN_FLIGHT;
            session.in_flight.drain(..excess);
            changed = true;
        }
        if session.recent_event_receipts.len() > MAX_EVENT_RECEIPTS {
            let excess = session.recent_event_receipts.len() - MAX_EVENT_RECEIPTS;
            session.recent_event_receipts.drain(..excess);
            changed = true;
        }
        if session.in_flight.is_empty() && session.active_segment_started_at.take().is_some() {
            changed = true;
        }
    }

    let summaries = state
        .history
        .iter()
        .chain(state.last_session_summary.iter());
    if summaries.into_iter().any(|summary| {
        !is_supported_timestamp(summary.start_time) || !is_supported_timestamp(summary.end_time)
    }) {
        return Err(());
    }

    Ok(changed)
}

/// Convert one session interval without wrapping, panicking, or accepting an
/// implausibly large span from a damaged state file.
pub(crate) fn bounded_elapsed_ms(start: i64, end: i64) -> i64 {
    match end.checked_sub(start) {
        Some(elapsed) if (0..=MAX_SESSION_SPAN_MS).contains(&elapsed) => elapsed,
        _ => 0,
    }
}

#[cfg(unix)]
fn capture_data_dir_identity(path: &Path) -> io::Result<DataDirIdentity> {
    data_dir_identity_from_metadata(fs::symlink_metadata(path)?)
}

#[cfg(unix)]
fn data_dir_identity_from_metadata(metadata: fs::Metadata) -> io::Result<DataDirIdentity> {
    validate_data_dir_metadata(&metadata)?;
    Ok(DataDirIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

#[cfg(unix)]
impl StateDirectory {
    fn open(path: &Path) -> io::Result<Self> {
        prepare_data_dir(path)?;

        let encoded_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "state directory path contains a null byte",
            )
        })?;
        let descriptor = unsafe {
            libc::open(
                encoded_path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if descriptor < 0 {
            return Err(io::Error::last_os_error());
        }

        let directory = unsafe { fs::File::from_raw_fd(descriptor) };
        let opened_identity = data_dir_identity_from_metadata(directory.metadata()?)?;
        let path_identity = capture_data_dir_identity(path)?;
        if opened_identity != path_identity {
            return Err(io::Error::other(
                "state directory changed while its handle was being opened",
            ));
        }

        Ok(Self { directory })
    }

    fn read_state(&self) -> io::Result<Option<StateFile>> {
        let mut file = match self.open_file_at(
            STATE_FILE_NAME,
            libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0,
        ) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let metadata = file.metadata()?;
        if !metadata.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "state.json must be a regular file",
            ));
        }

        let mut content = Vec::new();
        file.read_to_end(&mut content)?;
        Ok(Some(StateFile {
            content,
            mode: metadata.mode() & 0o7777,
            device: metadata.dev(),
            inode: metadata.ino(),
        }))
    }

    fn quarantine_corrupt_state(&self, state_file: &StateFile) -> bool {
        let timestamp = now_ms();
        for attempt in 0..1000 {
            let backup_name = format!("{STATE_FILE_NAME}.corrupt-{timestamp}-{attempt}");
            let mut backup = match self.create_private_file_at(&backup_name, state_file.mode) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(_) => return false,
            };

            if backup
                .write_all(&state_file.content)
                .and_then(|_| backup.sync_all())
                .is_err()
            {
                drop(backup);
                self.unlink_at(&backup_name).ok();
                return false;
            }
            drop(backup);

            // Do not accept a state file that another local writer replaced
            // after our read. The directory handle prevents path redirection;
            // this identity check also narrows the file-name race itself.
            if !self
                .state_name_matches(state_file.device, state_file.inode)
                .unwrap_or(false)
            {
                self.unlink_at(&backup_name).ok();
                return false;
            }

            // Leave the original in place until the first atomic save replaces
            // it with a recovery marker. A crash must not look like first run.
            return self.sync().is_ok();
        }

        false
    }

    fn atomic_write_state(&self, contents: &[u8]) -> io::Result<()> {
        let mode = self.state_file_mode()?;

        for _ in 0..1000 {
            let temp_id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let temp_name = format!(".{STATE_FILE_NAME}.tmp-{}-{temp_id}", std::process::id());
            let mut temp_file = match self.create_private_file_at(&temp_name, mode) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            };

            let write_result = temp_file
                .write_all(contents)
                .and_then(|_| temp_file.sync_all());
            drop(temp_file);

            let result = write_result
                .and_then(|_| self.rename_at(&temp_name, STATE_FILE_NAME))
                .and_then(|_| self.sync());
            if result.is_err() {
                self.unlink_at(&temp_name).ok();
            }
            return result;
        }

        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a unique state temp file",
        ))
    }

    fn state_file_mode(&self) -> io::Result<u32> {
        match self.open_file_at(
            STATE_FILE_NAME,
            libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0,
        ) {
            Ok(file) => {
                let metadata = file.metadata()?;
                if !metadata.file_type().is_file() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "state.json must be a regular file",
                    ));
                }
                Ok(metadata.mode() & 0o7777)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0o600),
            Err(error) => Err(error),
        }
    }

    fn state_name_matches(&self, device: u64, inode: u64) -> io::Result<bool> {
        let file = self.open_file_at(
            STATE_FILE_NAME,
            libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0,
        )?;
        let metadata = file.metadata()?;
        Ok(metadata.file_type().is_file() && metadata.dev() == device && metadata.ino() == inode)
    }

    fn create_private_file_at(&self, name: &str, mode: u32) -> io::Result<fs::File> {
        let file = self.open_file_at(
            name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode,
        )?;
        if let Err(error) = file.set_permissions(fs::Permissions::from_mode(mode)) {
            drop(file);
            self.unlink_at(name).ok();
            return Err(error);
        }
        Ok(file)
    }

    fn open_file_at(&self, name: &str, flags: libc::c_int, mode: u32) -> io::Result<fs::File> {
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
            Ok(unsafe { fs::File::from_raw_fd(descriptor) })
        }
    }

    fn unlink_at(&self, name: &str) -> io::Result<()> {
        let name = c_file_name(name)?;
        let result = unsafe { libc::unlinkat(self.directory.as_raw_fd(), name.as_ptr(), 0) };
        if result < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    fn rename_at(&self, from: &str, to: &str) -> io::Result<()> {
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

    fn sync(&self) -> io::Result<()> {
        self.directory.sync_all()
    }
}

#[cfg(unix)]
fn c_file_name(name: &str) -> io::Result<CString> {
    if name.as_bytes().contains(&b'/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "state file name must not contain a path separator",
        ));
    }
    CString::new(name).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "state file name contains a null byte",
        )
    })
}

#[cfg(not(unix))]
impl StateDirectory {
    fn open(path: &Path) -> io::Result<Self> {
        prepare_data_dir(path)?;
        Ok(Self {
            path: path.to_path_buf(),
        })
    }

    fn read_state(&self) -> io::Result<Option<StateFile>> {
        let path = self.path.join(STATE_FILE_NAME);
        match fs::read(&path) {
            Ok(content) => Ok(Some(StateFile {
                content,
                mode: state_file_mode(&path)?,
            })),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn quarantine_corrupt_state(&self, state_file: &StateFile) -> bool {
        let timestamp = now_ms();
        for attempt in 0..1000 {
            let backup_path = self
                .path
                .join(format!("{STATE_FILE_NAME}.corrupt-{timestamp}-{attempt}"));
            let mut backup = match open_private_state_file(&backup_path, state_file.mode) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(_) => return false,
            };
            if backup
                .write_all(&state_file.content)
                .and_then(|_| backup.sync_all())
                .is_err()
            {
                drop(backup);
                fs::remove_file(&backup_path).ok();
                return false;
            }
            drop(backup);
            return sync_directory(&self.path).is_ok();
        }
        false
    }

    fn atomic_write_state(&self, contents: &[u8]) -> io::Result<()> {
        atomic_write_state(&self.path.join(STATE_FILE_NAME), contents)
    }
}

#[cfg(not(unix))]
fn atomic_write_state(path: &Path, contents: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "state path has no parent"))?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_else(|| STATE_FILE_NAME.into());

    let mode = state_file_mode(path)?;

    for _ in 0..1000 {
        let temp_id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(".{file_name}.tmp-{}-{temp_id}", std::process::id()));
        let mut tmp_file = match open_private_state_file(&tmp_path, mode) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };

        let write_result = tmp_file
            .write_all(contents)
            .and_then(|_| tmp_file.sync_all());
        drop(tmp_file);

        let result = write_result
            .and_then(|_| fs::rename(&tmp_path, path))
            .and_then(|_| sync_directory(parent));
        if result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        return result;
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a unique state temp file",
    ))
}

#[cfg(not(unix))]
fn state_file_mode(_path: &Path) -> io::Result<u32> {
    Ok(0)
}

#[cfg(not(unix))]
fn open_private_state_file(path: &Path, _mode: u32) -> io::Result<fs::File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

#[cfg(not(unix))]
fn sync_directory(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionStats {
    pub duration_minutes: u32,
    pub interaction_count: u32,
    pub today_total_minutes: u32,
    pub today_sessions: u32,
    pub intensity: u8,
}

fn close_session(state: &mut AppState) -> Option<SessionSummary> {
    let session = state.current_session.take()?;
    let end_time = session
        .last_all_idle_at
        .or_else(|| session.recent_interactions.last().copied())
        .unwrap_or(session.start_time)
        .max(session.start_time);
    let duration_min = duration_minutes_from_ms(session.active_ms);

    let summary = SessionSummary {
        start_time: session.start_time,
        end_time,
        duration_minutes: duration_min,
        interaction_count: session.interaction_count,
        date: date_str_at(end_time),
        extra: session.extra,
    };

    if state.today.date == summary.date {
        state.today.sessions = state.today.sessions.saturating_add(1);
    }
    state.last_session_summary = Some(summary.clone());

    // Persist to history.
    state.history.push(summary.clone());
    if state.history.len() > MAX_HISTORY {
        let excess = state.history.len() - MAX_HISTORY;
        state.history.drain(..excess);
    }

    Some(summary)
}

fn now_ms() -> i64 {
    Local::now().timestamp_millis()
}

fn today_str() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_TEST_DIR: AtomicU64 = AtomicU64::new(0);

    fn temp_dir() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sequence = NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "breather-test-{}-{nanos}-{sequence}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).ok();
        dir
    }

    fn corrupt_backups(dir: &PathBuf) -> Vec<PathBuf> {
        let mut backups: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("state.json.corrupt-"))
            })
            .collect();
        backups.sort();
        backups
    }

    fn assert_duplicate_keys_disable_writes(original: &[u8]) {
        let dir = temp_dir();
        let state_path = dir.join(STATE_FILE_NAME);
        fs::write(&state_path, original).unwrap();

        let mgr = StateManager::with_data_dir(dir.clone());
        assert!(!mgr.activate_persistence());
        assert!(!mgr.codex_auto_setup_allowed());
        assert!(!mgr.dirty.load(Ordering::Acquire));
        mgr.record_interaction();
        assert_eq!(mgr.save().unwrap(), SaveStatus::Disabled);
        assert_eq!(fs::read(&state_path).unwrap(), original);
        assert!(
            corrupt_backups(&dir).is_empty(),
            "duplicate-key state must remain at its original path"
        );
    }

    #[test]
    fn fresh_state_uses_codex_but_missing_provider_deserializes_as_claude() {
        assert_eq!(
            AppState::default().monitoring_provider,
            MonitoringProvider::Codex
        );
        let legacy: AppState = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.monitoring_provider, MonitoringProvider::Claude);
        assert!(!legacy.codex_disconnected);
    }

    #[test]
    fn schema_two_upgrade_preserves_existing_active_timeline_and_claude_intent() {
        let mut state: AppState = serde_json::from_value(serde_json::json!({
            "schema_version": 2,
            "monitoring_configured": true,
            "monitoring_enabled": true,
            "current_session": {
                "start_time": 1_750_000_000_000i64,
                "active_ms": 120_000,
                "continuous_active_ms": 60_000,
                "interaction_count": 3,
                "last_all_idle_at": 1_750_000_120_000i64
            },
            "today": { "active_ms": 180_000, "total_minutes": 3 }
        }))
        .unwrap();
        assert!(normalize_loaded_state(&mut state).unwrap());
        assert_eq!(state.schema_version, 3);
        assert_eq!(state.monitoring_provider, MonitoringProvider::Claude);
        assert!(state.monitoring_enabled);
        assert_eq!(state.today.active_ms, 180_000);
        let session = state.current_session.as_ref().unwrap();
        assert_eq!(session.active_ms, 120_000);
        assert_eq!(session.continuous_active_ms, 60_000);
        assert_eq!(session.interaction_count, 3);
        assert!(state.history.is_empty());
    }

    #[test]
    fn codex_activation_settles_claude_and_requires_fresh_start_even_without_storage() {
        for writable in [false, true] {
            let dir = temp_dir();
            let mgr = StateManager::with_data_dir(dir.clone());
            if writable {
                assert!(mgr.activate_persistence());
            }
            {
                let mut state = mgr.state.lock().unwrap();
                state.monitoring_provider = MonitoringProvider::Claude;
                state.monitoring_configured = true;
                state.monitoring_enabled = true;
                state.claude_disconnected = true;
                state.intensity = 73;
            }
            mgr.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some("claude"),
                Some("turn"),
                now_ms() - 1_000,
            );
            let generation = mgr.monitoring_generation();
            let result = mgr.activate_codex_and_save().unwrap();
            assert_eq!(
                result,
                if writable {
                    SaveStatus::Saved
                } else {
                    SaveStatus::Disabled
                }
            );
            assert_ne!(generation, mgr.monitoring_generation());
            let state = mgr.state.lock().unwrap();
            assert_eq!(state.monitoring_provider, MonitoringProvider::Codex);
            assert!(!state.monitoring_configured);
            assert!(!state.monitoring_enabled);
            assert!(state.claude_disconnected);
            assert_eq!(state.intensity, 73);
            let session = state.current_session.as_ref().unwrap();
            assert!(session.in_flight.is_empty());
            assert!(session.active_ms >= 1_000);
            drop(state);
            if writable {
                let reloaded = StateManager::with_data_dir(dir);
                assert!(reloaded.activate_persistence());
                assert_eq!(
                    reloaded.monitoring_preference(),
                    mgr.monitoring_preference()
                );
            }
        }
    }

    #[test]
    fn codex_start_and_disconnect_do_not_change_claude_connection_intent() {
        let dir = temp_dir();
        let mgr = StateManager::with_data_dir(dir.clone());
        assert!(mgr.activate_persistence());
        {
            let mut state = mgr.state.lock().unwrap();
            state.claude_disconnected = true;
            state.codex_disconnected = true;
        }
        mgr.set_monitoring_enabled_and_save(true).unwrap();
        assert!(!mgr.monitoring_preference().disconnected);
        assert!(mgr.state.lock().unwrap().claude_disconnected);
        assert!(mgr
            .record_provider_event_when_enabled(
                MonitoringProvider::Claude,
                ActivityEventKind::UserPromptSubmit,
                Some("source"),
                Some("turn")
            )
            .is_none());
        assert!(
            mgr.record_provider_event_when_enabled(
                MonitoringProvider::Codex,
                ActivityEventKind::UserPromptSubmit,
                Some("source"),
                Some("turn")
            )
            .unwrap()
            .accepted
        );
        mgr.set_codex_disconnected_and_save(true).unwrap();
        assert!(mgr.monitoring_preference().disconnected);
        assert!(!mgr.monitoring_preference().enabled);
        assert!(mgr
            .state
            .lock()
            .unwrap()
            .current_session
            .as_ref()
            .unwrap()
            .in_flight
            .is_empty());
        let reloaded = StateManager::with_data_dir(dir);
        assert!(reloaded.activate_persistence());
        assert!(reloaded.monitoring_preference().disconnected);
        reloaded.set_codex_disconnected_and_save(false).unwrap();
        assert!(!reloaded.monitoring_preference().disconnected);
        assert!(!reloaded.monitoring_preference().enabled);
        assert!(reloaded.state.lock().unwrap().claude_disconnected);
    }

    #[test]
    fn codex_disconnect_without_storage_only_claims_pause_and_signal_is_not_persisted() {
        let mgr = StateManager::with_data_dir(temp_dir());
        mgr.state.lock().unwrap().monitoring_enabled = true;
        mgr.observe_codex_signal(ActivityEventKind::UserPromptSubmit, "source", Some("turn"));
        assert!(mgr.codex_signal_at().is_some());
        assert_eq!(
            mgr.set_codex_disconnected_and_save(true).unwrap(),
            SaveStatus::Disabled
        );
        assert!(!mgr.monitoring_preference().enabled);
        assert!(!mgr.monitoring_preference().disconnected);
        let encoded = serde_json::to_string(&*mgr.state.lock().unwrap()).unwrap();
        assert!(!encoded.contains("codex_signal_at"));
        mgr.reset_codex_signal();
        assert_eq!(mgr.codex_signal_at(), None);
    }

    #[test]
    fn verification_requires_the_same_live_turn_and_is_reset_on_reconnect() {
        use ActivityEventKind::*;
        let mgr = StateManager::with_data_dir(temp_dir());
        let observe = |kind, source, turn| mgr.observe_codex_signal(kind, source, turn);
        assert!(!observe(Stop, "a", Some("1")));
        assert!(!observe(UserPromptSubmit, "a", Some("1")));
        assert!(!observe(Stop, "b", Some("1")));
        assert!(!observe(Stop, "a", Some("2")));
        assert!(!observe(Interrupt, "a", Some("1")));
        assert!(!observe(Stop, "a", Some("1")));
        assert!(!observe(UserPromptSubmit, "a", Some("2")));
        assert!(!observe(UserPromptSubmit, "b", Some("2")));
        assert!(!observe(SessionEnd, "a", None));
        assert!(!observe(Stop, "a", Some("2")));
        assert!(!mgr.codex_connection_verified());
        assert!(observe(Stop, "b", Some("2")));
        assert!(!observe(Stop, "b", Some("2")));
        assert!(mgr.codex_connection_verified());
        mgr.reset_codex_signal();
        assert!(!mgr.codex_connection_verified());
        assert!(!observe(UserPromptSubmit, "a", Some("3")));
        mgr.reset_codex_signal();
        assert!(!observe(Stop, "a", Some("3")));
        assert!(!mgr.codex_connection_verified());
    }

    #[test]
    fn verification_bounds_unmatched_turns_without_persisting_them() {
        use ActivityEventKind::*;
        let mgr = StateManager::with_data_dir(temp_dir());
        assert!(mgr.activate_persistence());
        mgr.save().unwrap();
        for i in 0..=MAX_IN_FLIGHT {
            mgr.observe_codex_signal(UserPromptSubmit, "source", Some(&i.to_string()));
        }
        assert_eq!(
            mgr.codex_connection.lock().unwrap().pending.len(),
            MAX_IN_FLIGHT
        );
        assert!(!mgr.observe_codex_signal(Stop, "source", Some("0")));
        assert!(mgr.observe_codex_signal(Stop, "source", Some("1")));
        assert!(mgr.codex_connection.lock().unwrap().pending.is_empty());
        assert_eq!(mgr.save().unwrap(), SaveStatus::Unchanged);
    }

    #[test]
    fn remaining_hooks_cannot_signal_a_connection_while_disconnected() {
        let mgr = StateManager::with_data_dir(temp_dir());
        assert!(mgr.activate_persistence());
        mgr.set_codex_disconnected_and_save(true).unwrap();
        for event in [ActivityEventKind::UserPromptSubmit, ActivityEventKind::Stop] {
            assert!(!mgr.observe_codex_signal(event, "source", Some("turn")));
        }
        assert_eq!(mgr.codex_signal_at(), None);
        assert!(!mgr.codex_connection_verified());
    }

    #[test]
    fn terminal_events_before_submit_never_open_or_reopen_a_turn() {
        for terminal in [ActivityEventKind::Stop, ActivityEventKind::Interrupt] {
            for existing_session in [false, true] {
                let mgr = StateManager::with_data_dir(temp_dir());
                let start = 1_750_000_000_000;
                if existing_session {
                    mgr.record_event_at(
                        ActivityEventKind::UserPromptSubmit,
                        Some("other"),
                        Some("other-turn"),
                        start,
                    );
                }
                let completion =
                    mgr.record_event_at(terminal, Some("source"), Some("turn"), start + 1);
                assert!(!completion.should_check_fatigue);
                let delayed = mgr.record_event_at(
                    ActivityEventKind::UserPromptSubmit,
                    Some("source"),
                    Some("turn"),
                    start + 2,
                );
                assert!(!delayed.accepted);
                let duplicate =
                    mgr.record_event_at(terminal, Some("source"), Some("turn"), start + 3);
                assert!(!duplicate.accepted);
                let state = mgr.state.lock().unwrap();
                if existing_session {
                    let session = state.current_session.as_ref().unwrap();
                    assert_eq!(session.interaction_count, 1);
                    assert_eq!(session.in_flight.len(), 1);
                    assert_eq!(session.in_flight[0].source_id.as_deref(), Some("other"));
                } else {
                    assert!(state.current_session.is_none());
                }
            }
        }
    }

    #[test]
    fn interrupt_settles_time_without_reminder_and_late_stop_is_ignored() {
        let mgr = StateManager::with_data_dir(temp_dir());
        let start = 1_750_000_000_000;
        mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source"),
            Some("turn"),
            start,
        );
        mgr.state
            .lock()
            .unwrap()
            .current_session
            .as_mut()
            .unwrap()
            .suppress_reminders_until_idle = false;
        let interrupted = mgr.record_event_at(
            ActivityEventKind::Interrupt,
            Some("source"),
            Some("turn"),
            start + 60_000,
        );
        assert!(interrupted.accepted);
        assert!(!interrupted.should_check_fatigue);
        let late_stop = mgr.record_event_at(
            ActivityEventKind::Stop,
            Some("source"),
            Some("turn"),
            start + 120_000,
        );
        assert!(!late_stop.accepted);
        assert!(!late_stop.should_check_fatigue);
        let state = mgr.state.lock().unwrap();
        let session = state.current_session.as_ref().unwrap();
        assert!(session.in_flight.is_empty());
        assert_eq!(session.active_ms, 60_000);
    }

    #[test]
    fn session_end_settles_only_its_source_and_allows_a_new_turn_after_resume() {
        let mgr = StateManager::with_data_dir(temp_dir());
        let start = 1_750_000_000_000;
        for (source, turn) in [("a", "a1"), ("a", "a2"), ("b", "b1")] {
            mgr.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some(source),
                Some(turn),
                start,
            );
        }
        let end = mgr.record_event_at(
            ActivityEventKind::SessionEnd,
            Some("a"),
            None,
            start + 60_000,
        );
        assert!(!end.should_check_fatigue);
        assert!(
            !mgr.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some("a"),
                Some("a1"),
                start + 60_001
            )
            .accepted
        );
        {
            let state = mgr.state.lock().unwrap();
            let session = state.current_session.as_ref().unwrap();
            assert_eq!(session.in_flight.len(), 1);
            assert_eq!(session.in_flight[0].source_id.as_deref(), Some("b"));
        }
        let end = mgr.record_event_at(
            ActivityEventKind::SessionEnd,
            Some("b"),
            None,
            start + 120_000,
        );
        assert!(!end.should_check_fatigue);
        assert_eq!(
            mgr.state
                .lock()
                .unwrap()
                .current_session
                .as_ref()
                .unwrap()
                .active_ms,
            120_000
        );
        assert!(
            mgr.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some("a"),
                Some("new-turn"),
                start + 120_001
            )
            .accepted
        );
    }

    #[test]
    fn known_unmatched_source_cannot_close_the_only_other_turn() {
        for terminal in [
            ActivityEventKind::Stop,
            ActivityEventKind::Interrupt,
            ActivityEventKind::SessionEnd,
        ] {
            let mgr = StateManager::with_data_dir(temp_dir());
            let start = 1_750_000_000_000;
            mgr.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some("a"),
                Some("shared-turn"),
                start,
            );
            let outcome = mgr.record_event_at(terminal, Some("b"), None, start + 1);
            assert!(!outcome.should_check_fatigue);
            let outcome = mgr.record_event_at(terminal, Some("b"), Some("shared-turn"), start + 2);
            assert!(!outcome.should_check_fatigue);
            assert_eq!(
                mgr.state
                    .lock()
                    .unwrap()
                    .current_session
                    .as_ref()
                    .unwrap()
                    .in_flight
                    .len(),
                1
            );
            // Equal turn IDs in different sessions are not duplicate prompts.
            assert!(
                mgr.record_event_at(
                    ActivityEventKind::UserPromptSubmit,
                    Some("c"),
                    Some("shared-turn"),
                    start + 3
                )
                .accepted
            );
        }
    }

    #[test]
    fn terminal_receipts_are_bounded_and_survive_without_an_active_work_block() {
        let dir = temp_dir();
        let mgr = StateManager::with_data_dir(dir.clone());
        assert!(mgr.activate_persistence());
        let start = now_ms();
        for index in 0..MAX_EVENT_RECEIPTS + 5 {
            mgr.record_event_at(
                ActivityEventKind::Interrupt,
                Some("source"),
                Some(&format!("turn-{index}")),
                start,
            );
        }
        assert_eq!(
            mgr.state.lock().unwrap().recent_terminal_receipts.len(),
            MAX_EVENT_RECEIPTS
        );
        mgr.save().unwrap();
        let reloaded = StateManager::with_data_dir(dir);
        assert!(reloaded.activate_persistence());
        assert!(
            !reloaded
                .record_event_at(
                    ActivityEventKind::UserPromptSubmit,
                    Some("source"),
                    Some("turn-5"),
                    start + 1
                )
                .accepted
        );
        assert!(
            reloaded
                .record_event_at(
                    ActivityEventKind::UserPromptSubmit,
                    Some("source"),
                    Some("new"),
                    start + MAX_TURN_MS + 1
                )
                .accepted
        );
        assert!(reloaded
            .state
            .lock()
            .unwrap()
            .recent_terminal_receipts
            .is_empty());
    }

    #[test]
    fn submit_counts_one_interaction_and_stop_only_closes_the_turn() {
        let mgr = StateManager::with_data_dir(temp_dir());
        let start = 1_750_000_000_000;

        let submitted = mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source-a"),
            Some("turn-a"),
            start,
        );
        assert!(submitted.accepted);
        assert!(submitted.is_new_session);
        assert!(!submitted.should_check_fatigue);

        let stopped = mgr.record_event_at(
            ActivityEventKind::Stop,
            Some("source-a"),
            Some("turn-a"),
            start + 10 * 60_000,
        );
        assert!(stopped.accepted);
        assert!(
            !stopped.should_check_fatigue,
            "the first turn is a grace turn"
        );

        let state = mgr.state.lock().unwrap();
        let session = state.current_session.as_ref().unwrap();
        assert_eq!(session.interaction_count, 1);
        assert_eq!(session.recent_interactions, vec![start]);
        assert_eq!(session.active_ms, 10 * 60_000);
        assert!(session.in_flight.is_empty());
    }

    #[test]
    fn parallel_claude_turns_share_one_active_timeline() {
        let mgr = StateManager::with_data_dir(temp_dir());
        let start = 1_750_000_000_000;
        mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source-a"),
            Some("turn-a"),
            start,
        );
        mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source-b"),
            Some("turn-b"),
            start + 2 * 60_000,
        );
        mgr.record_event_at(
            ActivityEventKind::Stop,
            Some("source-b"),
            Some("turn-b"),
            start + 10 * 60_000,
        );
        mgr.record_event_at(
            ActivityEventKind::Stop,
            Some("source-a"),
            Some("turn-a"),
            start + 20 * 60_000,
        );

        let state = mgr.state.lock().unwrap();
        let session = state.current_session.as_ref().unwrap();
        assert_eq!(session.interaction_count, 2);
        assert_eq!(session.active_ms, 20 * 60_000);
        assert_eq!(session.continuous_active_ms, 20 * 60_000);
        assert!(session.in_flight.is_empty());
    }

    #[test]
    fn duplicate_lifecycle_events_are_idempotent() {
        let mgr = StateManager::with_data_dir(temp_dir());
        let start = 1_750_000_000_000;
        assert!(
            mgr.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some("source-a"),
                Some("turn-a"),
                start,
            )
            .accepted
        );
        assert!(
            !mgr.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some("source-a"),
                Some("turn-a"),
                start + 1,
            )
            .accepted
        );
        assert!(
            mgr.record_event_at(
                ActivityEventKind::Stop,
                Some("source-a"),
                Some("turn-a"),
                start + 60_000,
            )
            .accepted
        );
        assert!(
            !mgr.record_event_at(
                ActivityEventKind::Stop,
                Some("source-a"),
                Some("turn-a"),
                start + 60_001,
            )
            .accepted
        );

        let state = mgr.state.lock().unwrap();
        let session = state.current_session.as_ref().unwrap();
        assert_eq!(session.interaction_count, 1);
        assert_eq!(session.active_ms, 60_000);
    }

    #[test]
    fn a_twenty_nine_minute_rest_is_not_counted_as_work() {
        let mgr = StateManager::with_data_dir(temp_dir());
        let start = 1_750_000_000_000;
        mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source-a"),
            Some("turn-a"),
            start,
        );
        mgr.record_event_at(
            ActivityEventKind::Stop,
            Some("source-a"),
            Some("turn-a"),
            start + 20 * 60_000,
        );

        let resumed = mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source-a"),
            Some("turn-b"),
            start + 49 * 60_000,
        );
        assert!(
            !resumed.is_new_session,
            "30 minutes still defines history blocks"
        );
        {
            let state = mgr.state.lock().unwrap();
            let session = state.current_session.as_ref().unwrap();
            assert_eq!(session.active_ms, 20 * 60_000);
            assert_eq!(session.continuous_active_ms, 0);
            assert_eq!(session.last_break_duration_ms, Some(29 * 60_000));
        }

        let stopped = mgr.record_event_at(
            ActivityEventKind::Stop,
            Some("source-a"),
            Some("turn-b"),
            start + 50 * 60_000,
        );
        assert!(
            !stopped.should_check_fatigue,
            "the return turn is a grace turn"
        );
        let state = mgr.state.lock().unwrap();
        let session = state.current_session.as_ref().unwrap();
        assert_eq!(session.active_ms, 21 * 60_000);
        assert_eq!(session.continuous_active_ms, 60_000);
    }

    #[test]
    fn exactly_thirty_idle_minutes_starts_a_new_history_block() {
        let mgr = StateManager::with_data_dir(temp_dir());
        let start = 1_750_000_000_000;
        mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source-a"),
            Some("turn-a"),
            start,
        );
        mgr.record_event_at(
            ActivityEventKind::Stop,
            Some("source-a"),
            Some("turn-a"),
            start + 20 * 60_000,
        );
        let resumed = mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source-a"),
            Some("turn-b"),
            start + 50 * 60_000,
        );

        assert!(resumed.is_new_session);
        assert_eq!(resumed.previous_summary.unwrap().duration_minutes, 20);
        let state = mgr.state.lock().unwrap();
        assert_eq!(state.history.len(), 1);
        assert_eq!(state.current_session.as_ref().unwrap().interaction_count, 1);
    }

    #[test]
    fn active_time_crossing_midnight_only_credits_the_new_day_portion() {
        let mgr = StateManager::with_data_dir(temp_dir());
        let midnight = local_day_start_ms(now_ms()).unwrap();
        let start = midnight - 60_000;
        mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source-a"),
            Some("turn-a"),
            start,
        );
        mgr.record_event_at(
            ActivityEventKind::Stop,
            Some("source-a"),
            Some("turn-a"),
            midnight + 60_000,
        );

        let state = mgr.state.lock().unwrap();
        assert_eq!(
            state.current_session.as_ref().unwrap().active_ms,
            2 * 60_000
        );
        assert_eq!(state.today.date, date_str_at(midnight + 60_000));
        assert_eq!(state.today.active_ms, 60_000);
        assert_eq!(state.today.total_minutes, 1);
    }

    #[test]
    fn cross_midnight_history_keeps_wall_span_but_labels_active_duration() {
        let mgr = StateManager::with_data_dir(temp_dir());
        let midnight = local_day_start_ms(now_ms()).unwrap();
        mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source-a"),
            Some("turn-a"),
            midnight - 60_000,
        );
        mgr.record_event_at(
            ActivityEventKind::Stop,
            Some("source-a"),
            Some("turn-a"),
            midnight + 60_000,
        );
        mgr.close_current_session();

        let state = mgr.state.lock().unwrap();
        let summary = state.history.last().unwrap();
        assert_eq!(summary.start_time, midnight - 60_000);
        assert_eq!(summary.end_time, midnight + 60_000);
        assert_eq!(summary.duration_minutes, 2);
        assert_eq!(state.today.total_minutes, 1);
    }

    #[test]
    fn stats_do_not_carry_yesterdays_session_count_across_midnight() {
        let mgr = StateManager::with_data_dir(temp_dir());
        let midnight = local_day_start_ms(now_ms()).unwrap();
        {
            let mut state = mgr.state.lock().unwrap();
            state.today = DayState {
                date: date_str_at(midnight - 1),
                sessions: 3,
                ..DayState::default()
            };
            state.current_session = Some(SessionState {
                start_time: midnight - 60_000,
                interaction_count: 1,
                recent_interactions: vec![midnight + 1],
                active_ms: 60_001,
                last_all_idle_at: Some(midnight + 1),
                ..SessionState::default()
            });
        }

        let stats = mgr.get_stats().unwrap();
        assert_eq!(stats.today_sessions, 1);
        assert_eq!(mgr.state.lock().unwrap().today.sessions, 3);
    }

    #[test]
    fn five_minute_break_boundary_resets_continuous_fatigue() {
        let start = 1_750_000_000_000;

        let short_mgr = StateManager::with_data_dir(temp_dir());
        short_mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source-a"),
            Some("turn-a"),
            start,
        );
        short_mgr.record_event_at(
            ActivityEventKind::Stop,
            Some("source-a"),
            Some("turn-a"),
            start + 10 * 60_000,
        );
        short_mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source-a"),
            Some("turn-b"),
            start + 15 * 60_000 - 1,
        );
        assert_eq!(
            short_mgr
                .state
                .lock()
                .unwrap()
                .current_session
                .as_ref()
                .unwrap()
                .continuous_active_ms,
            15 * 60_000 - 1
        );

        let break_mgr = StateManager::with_data_dir(temp_dir());
        break_mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source-a"),
            Some("turn-a"),
            start,
        );
        break_mgr.record_event_at(
            ActivityEventKind::Stop,
            Some("source-a"),
            Some("turn-a"),
            start + 10 * 60_000,
        );
        break_mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source-a"),
            Some("turn-b"),
            start + 15 * 60_000,
        );
        let state = break_mgr.state.lock().unwrap();
        let session = state.current_session.as_ref().unwrap();
        assert_eq!(session.continuous_active_ms, 0);
        assert_eq!(session.last_break_duration_ms, Some(5 * 60_000));
    }

    #[test]
    fn five_idle_minutes_immediately_project_a_recovered_character_state() {
        let session = SessionState {
            active_ms: 90 * 60_000,
            continuous_active_ms: 90 * 60_000,
            last_all_idle_at: Some(1_750_000_000_000),
            ..SessionState::default()
        };

        assert_eq!(
            projected_continuous_active_ms(&session, 1_750_000_000_000 + 5 * 60_000 - 1),
            90 * 60_000
        );
        assert_eq!(
            projected_continuous_active_ms(&session, 1_750_000_000_000 + 5 * 60_000),
            0
        );
        assert_eq!(session.active_ms, 90 * 60_000);
    }

    #[test]
    fn missing_turn_ids_degrade_safely_without_merging_sources() {
        let mgr = StateManager::with_data_dir(temp_dir());
        let start = 1_750_000_000_000;
        assert!(
            mgr.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some("source-a"),
                None,
                start,
            )
            .accepted
        );
        assert!(
            !mgr.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some("source-a"),
                None,
                start + 500,
            )
            .accepted
        );
        assert!(
            mgr.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some("source-b"),
                None,
                start + 500,
            )
            .accepted
        );
        assert!(
            mgr.record_event_at(
                ActivityEventKind::Stop,
                Some("source-a"),
                None,
                start + 60_000
            )
            .accepted
        );
        assert!(
            mgr.record_event_at(
                ActivityEventKind::Stop,
                Some("source-b"),
                None,
                start + 120_000
            )
            .accepted
        );

        let state = mgr.state.lock().unwrap();
        let session = state.current_session.as_ref().unwrap();
        assert_eq!(session.interaction_count, 2);
        assert_eq!(session.active_ms, 120_000);
    }

    #[test]
    fn many_concurrent_sources_count_time_once_and_keep_every_interaction() {
        const SOURCE_COUNT: usize = 50;
        let mgr = Arc::new(StateManager::with_data_dir(temp_dir()));
        let barrier = Arc::new(Barrier::new(SOURCE_COUNT));
        let start = 1_750_000_000_000;
        let end = start + 10 * 60_000;
        let mut threads = Vec::new();

        for index in 0..SOURCE_COUNT {
            let mgr = Arc::clone(&mgr);
            let barrier = Arc::clone(&barrier);
            threads.push(std::thread::spawn(move || {
                let source = format!("source-{index}");
                let turn = format!("turn-{index}");
                assert!(
                    mgr.record_event_at(
                        ActivityEventKind::UserPromptSubmit,
                        Some(&source),
                        Some(&turn),
                        start,
                    )
                    .accepted
                );
                barrier.wait();
                assert!(
                    mgr.record_event_at(ActivityEventKind::Stop, Some(&source), Some(&turn), end,)
                        .accepted
                );
            }));
        }
        for thread in threads {
            thread.join().unwrap();
        }

        let state = mgr.state.lock().unwrap();
        let session = state.current_session.as_ref().unwrap();
        assert_eq!(session.interaction_count, SOURCE_COUNT as u32);
        assert_eq!(session.active_ms, 10 * 60_000);
        assert!(session.in_flight.is_empty());
    }

    #[test]
    fn a_recently_capped_reply_can_check_once_without_extending_activity() {
        let start = 1_750_000_000_000;
        let deadline = start + MAX_TURN_MS;
        for (late, ran_timer, expected) in [
            (-1, false, true),
            (0, false, true),
            (120_000, true, true),
            (RESTORATIVE_BREAK_MS - 1, false, true),
            (RESTORATIVE_BREAK_MS, true, false),
            (RESTORATIVE_BREAK_MS + 1, false, false),
        ] {
            let mgr = StateManager::with_data_dir(temp_dir());
            mgr.set_intensity(100);
            mgr.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some("a"),
                Some("t"),
                start,
            );
            if ran_timer {
                assert!(expire_stale_turns(&mut mgr.state.lock().unwrap(), deadline));
            }
            let now = deadline + late;
            let stop = mgr.record_event_at(ActivityEventKind::Stop, Some("a"), Some("t"), now);
            assert_eq!(stop.should_check_fatigue, expected, "late by {late} ms");
            assert!(
                !mgr.record_event_at(ActivityEventKind::Stop, Some("a"), Some("t"), now + 1)
                    .should_check_fatigue
            );
            let state = mgr.state.lock().unwrap();
            let session = state.current_session.as_ref().unwrap();
            assert_eq!(session.last_all_idle_at, Some(deadline.min(now)));
            assert_eq!(session.active_ms, (deadline.min(now) - start) as u64);
            assert!(session.in_flight.is_empty());
        }
    }

    #[test]
    fn pause_or_terminal_event_invalidates_a_capped_reply() {
        let start = 1_750_000_000_000;
        let deadline = start + MAX_TURN_MS;
        for terminal in [
            None,
            Some(ActivityEventKind::SessionEnd),
            Some(ActivityEventKind::Interrupt),
        ] {
            let mgr = StateManager::with_data_dir(temp_dir());
            mgr.set_intensity(100);
            mgr.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some("a"),
                Some("t"),
                start,
            );
            assert!(expire_stale_turns(&mut mgr.state.lock().unwrap(), deadline));
            if let Some(kind) = terminal {
                let id = (kind == ActivityEventKind::Interrupt).then_some("t");
                mgr.record_event_at(kind, Some("a"), id, deadline + 1);
            } else {
                begin_monitoring_inactive_period(&mut mgr.state.lock().unwrap(), deadline + 1);
            }
            assert!(
                !mgr.record_event_at(ActivityEventKind::Stop, Some("a"), Some("t"), deadline + 2)
                    .should_check_fatigue
            );
        }
    }

    #[test]
    fn a_late_exact_stop_cannot_close_a_new_turn_from_the_same_source() {
        let mgr = StateManager::with_data_dir(temp_dir());
        let start = 1_750_000_000_000;
        mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source-a"),
            Some("old-turn"),
            start,
        );
        // This Submit expires old-turn at its 30-minute cap and starts a new
        // turn for the same Claude session.
        mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source-a"),
            Some("new-turn"),
            start + 31 * 60_000,
        );
        let late = mgr.record_event_at(
            ActivityEventKind::Stop,
            Some("source-a"),
            Some("old-turn"),
            start + 32 * 60_000,
        );
        assert!(!late.should_check_fatigue);
        {
            let state = mgr.state.lock().unwrap();
            let session = state.current_session.as_ref().unwrap();
            assert_eq!(session.in_flight.len(), 1);
            assert_eq!(session.in_flight[0].turn_id.as_deref(), Some("new-turn"));
        }

        let current = mgr.record_event_at(
            ActivityEventKind::Stop,
            Some("source-a"),
            Some("new-turn"),
            start + 40 * 60_000,
        );
        assert!(current.should_check_fatigue);
        assert!(mgr
            .state
            .lock()
            .unwrap()
            .current_session
            .as_ref()
            .unwrap()
            .in_flight
            .is_empty());
    }

    #[test]
    fn unknown_stop_never_claims_a_reminder_or_changes_activity() {
        let mgr = StateManager::with_data_dir(temp_dir());
        let start = 1_750_000_000_000;
        mgr.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source-a"),
            Some("turn-a"),
            start,
        );
        let unknown = mgr.record_event_at(
            ActivityEventKind::Stop,
            Some("source-x"),
            Some("unknown-turn"),
            start + 60_000,
        );
        assert!(unknown.accepted);
        assert!(!unknown.should_check_fatigue);
        let state = mgr.state.lock().unwrap();
        let session = state.current_session.as_ref().unwrap();
        assert_eq!(session.active_ms, 0);
        assert_eq!(session.in_flight.len(), 1);
    }

    #[test]
    fn duplicate_unknown_top_level_key_disables_writes_without_touching_state() {
        assert_duplicate_keys_disable_writes(
            br#"{"schema_version":1,"future":"first","future":"second"}"#,
        );
    }

    #[test]
    fn duplicate_unknown_nested_key_disables_writes_without_touching_state() {
        assert_duplicate_keys_disable_writes(
            br#"{"schema_version":1,"current_session":{"start_time":1000,"future":1,"future":2}}"#,
        );
    }

    #[test]
    fn duplicate_key_deep_inside_unknown_value_disables_writes_without_touching_state() {
        assert_duplicate_keys_disable_writes(
            br#"{"schema_version":1,"future":{"nested":{"value":1,"value":2}}}"#,
        );
    }

    #[test]
    fn duplicate_schema_current_then_future_disables_writes_without_touching_state() {
        assert_duplicate_keys_disable_writes(
            br#"{"schema_version":1,"schema_version":2,"intensity":50}"#,
        );
    }

    #[test]
    fn duplicate_schema_future_then_current_disables_writes_without_touching_state() {
        assert_duplicate_keys_disable_writes(
            br#"{"schema_version":2,"schema_version":1,"intensity":50}"#,
        );
    }

    #[test]
    fn duplicate_known_nested_key_disables_writes_without_touching_state() {
        assert_duplicate_keys_disable_writes(
            br#"{"schema_version":1,"current_session":{"start_time":1000,"start_time":2000}}"#,
        );
    }

    #[test]
    fn first_interaction_creates_session() {
        let mgr = StateManager::with_data_dir(temp_dir());
        let (is_new, prev) = mgr.record_interaction();
        assert!(is_new);
        assert!(prev.is_none());
        let stats = mgr.get_stats().unwrap();
        assert_eq!(stats.interaction_count, 1);
    }

    #[test]
    fn rapid_interactions_stay_in_same_session() {
        let mgr = StateManager::with_data_dir(temp_dir());
        mgr.record_interaction();
        let (is_new, _) = mgr.record_interaction();
        assert!(!is_new);
        let (is_new, _) = mgr.record_interaction();
        assert!(!is_new);
        assert_eq!(mgr.get_stats().unwrap().interaction_count, 3);
    }

    #[test]
    fn stale_session_closes_and_starts_new() {
        let mgr = StateManager::with_data_dir(temp_dir());
        mgr.record_interaction();

        // Backdate the session so it looks stale.
        {
            let mut s = mgr.state.lock().unwrap();
            if let Some(ref mut session) = s.current_session {
                let old = now_ms() - STALE_MS - 1000;
                session.start_time = old;
                session.recent_interactions = vec![old];
                session.last_all_idle_at = Some(old);
            }
        }

        let (is_new, prev) = mgr.record_interaction();
        assert!(is_new, "should detect stale and start new session");
        assert!(prev.is_some(), "previous session should be summarized");
    }

    #[test]
    fn intensity_is_clamped() {
        let mgr = StateManager::with_data_dir(temp_dir());
        mgr.set_intensity(0);
        assert_eq!(mgr.state.lock().unwrap().intensity, 1);
        mgr.set_intensity(200);
        assert_eq!(mgr.state.lock().unwrap().intensity, 100);
        mgr.set_intensity(50);
        assert_eq!(mgr.state.lock().unwrap().intensity, 50);
    }

    #[test]
    fn today_total_is_zero_without_session() {
        let mgr = StateManager::with_data_dir(temp_dir());
        assert_eq!(mgr.get_today_total(), 0);
    }

    #[test]
    fn close_current_session_finalizes() {
        let mgr = StateManager::with_data_dir(temp_dir());
        mgr.record_interaction();
        assert!(mgr.get_stats().is_some());
        mgr.close_current_session();
        assert!(mgr.get_stats().is_none(), "session should be gone");
        assert_eq!(
            mgr.state.lock().unwrap().history.len(),
            1,
            "history should have summary"
        );
    }

    #[test]
    fn save_uses_atomic_rename() {
        let dir = temp_dir();
        let mgr = StateManager::with_data_dir(dir.clone());
        assert!(mgr.activate_persistence());
        mgr.record_interaction();
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);
        let state_file = dir.join("state.json");
        let tmp_file = dir.join("state.json.tmp");
        assert!(state_file.exists(), "state.json should exist");
        assert!(!tmp_file.exists(), "tmp file should be gone after rename");
    }

    #[test]
    fn save_and_reload_roundtrip() {
        let dir = temp_dir();
        {
            let mgr = StateManager::with_data_dir(dir.clone());
            assert!(mgr.activate_persistence());
            mgr.record_interaction();
            mgr.record_interaction();
            mgr.set_intensity(75);
            assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);
        }
        let mgr2 = StateManager::with_data_dir(dir);
        assert!(mgr2.activate_persistence());
        assert_eq!(mgr2.state.lock().unwrap().intensity, 75);
        assert_eq!(mgr2.get_stats().unwrap().interaction_count, 2);
    }

    #[test]
    fn non_owner_cannot_overwrite_newer_state() {
        let dir = temp_dir();
        let owner = StateManager::with_data_dir(dir.clone());
        assert!(owner.activate_persistence());
        owner.set_intensity(25);
        assert_eq!(owner.save().unwrap(), SaveStatus::Saved);

        // This represents a second app instance created while the first owns
        // the HTTP listener. It may mutate its in-memory snapshot while
        // shutting down, but it must never persist that snapshot.
        let non_owner = StateManager::with_data_dir(dir.clone());
        non_owner.set_intensity(99);

        owner.set_intensity(75);
        assert_eq!(owner.save().unwrap(), SaveStatus::Saved);
        non_owner.close_current_session();
        assert_eq!(non_owner.save().unwrap(), SaveStatus::Disabled);

        let saved: AppState =
            serde_json::from_slice(&fs::read(dir.join("state.json")).unwrap()).unwrap();
        assert_eq!(saved.intensity, 75);
    }

    #[test]
    fn activation_reloads_the_latest_state() {
        let dir = temp_dir();
        let first = StateManager::with_data_dir(dir.clone());
        assert!(first.activate_persistence());
        first.set_intensity(20);
        assert_eq!(first.save().unwrap(), SaveStatus::Saved);

        let waiting = StateManager::with_data_dir(dir.clone());
        first.set_intensity(80);
        assert_eq!(first.save().unwrap(), SaveStatus::Saved);

        assert!(waiting.activate_persistence());
        assert_eq!(waiting.state.lock().unwrap().intensity, 80);
    }

    #[test]
    fn save_uses_a_unique_temp_file_and_preserves_legacy_temp() {
        let dir = temp_dir();
        let legacy_tmp = dir.join("state.json.tmp");
        fs::write(&legacy_tmp, b"left by an older process").unwrap();

        let mgr = StateManager::with_data_dir(dir.clone());
        assert!(mgr.activate_persistence());
        mgr.set_intensity(72);
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);

        assert_eq!(fs::read(&legacy_tmp).unwrap(), b"left by an older process");
        let saved: AppState =
            serde_json::from_slice(&fs::read(dir.join("state.json")).unwrap()).unwrap();
        assert_eq!(saved.intensity, 72);
    }

    #[test]
    fn failed_disk_save_keeps_changes_dirty_and_a_later_save_retries() {
        let dir = temp_dir();
        let state_path = dir.join(STATE_FILE_NAME);
        let parked_state = dir.join("state.json.parked-for-test");
        let mgr = StateManager::with_data_dir(dir.clone());
        assert!(mgr.activate_persistence());
        mgr.set_intensity(25);
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);
        assert!(!mgr.dirty.load(Ordering::Acquire));

        let old_bytes = fs::read(&state_path).unwrap();

        // A directory at the final file name cannot be atomically replaced by
        // a regular file. This creates a deterministic write failure without
        // invalidating the manager's intentionally long-lived directory fd.
        fs::rename(&state_path, &parked_state).unwrap();
        fs::create_dir(&state_path).unwrap();

        mgr.set_intensity(85);
        let first_failure = mgr.save().unwrap_err();
        assert!(first_failure.should_notify_user());
        let repeated_failure = mgr.save().unwrap_err();
        assert!(!repeated_failure.should_notify_user());
        assert!(mgr.dirty.load(Ordering::Acquire));
        assert_eq!(fs::read(&parked_state).unwrap(), old_bytes);

        fs::remove_dir(&state_path).unwrap();
        fs::rename(&parked_state, &state_path).unwrap();

        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);
        assert!(!mgr.dirty.load(Ordering::Acquire));
        assert!(!mgr.save_failure_reported.load(Ordering::Acquire));

        // A later, distinct failure episode is allowed one fresh warning.
        fs::rename(&state_path, &parked_state).unwrap();
        fs::create_dir(&state_path).unwrap();
        mgr.set_intensity(95);
        let later_failure = mgr.save().unwrap_err();
        assert!(later_failure.should_notify_user());
        let repeated_later_failure = mgr.save().unwrap_err();
        assert!(!repeated_later_failure.should_notify_user());
        fs::remove_dir(&state_path).unwrap();
        fs::rename(&parked_state, &state_path).unwrap();

        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);
        assert!(!mgr.save_failure_reported.load(Ordering::Acquire));
        let saved: AppState =
            serde_json::from_slice(&fs::read(dir.join("state.json")).unwrap()).unwrap();
        assert_eq!(saved.intensity, 95);
        assert_eq!(mgr.save().unwrap(), SaveStatus::Unchanged);
    }

    #[test]
    fn failed_intensity_save_rolls_back_before_a_later_retry() {
        let dir = temp_dir();
        let state_path = dir.join(STATE_FILE_NAME);
        let parked_state = dir.join("state.json.parked-for-intensity-test");
        let mgr = StateManager::with_data_dir(dir.clone());
        assert!(mgr.activate_persistence());
        mgr.set_intensity(25);
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);

        fs::rename(&state_path, &parked_state).unwrap();
        fs::create_dir(&state_path).unwrap();

        assert!(mgr.set_intensity_and_save(85).is_err());
        assert_eq!(mgr.state.lock().unwrap().intensity, 25);
        assert!(mgr.dirty.load(Ordering::Acquire));

        let still_saved: AppState =
            serde_json::from_slice(&fs::read(&parked_state).unwrap()).unwrap();
        assert_eq!(still_saved.intensity, 25);

        fs::remove_dir(&state_path).unwrap();
        fs::rename(&parked_state, &state_path).unwrap();

        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);
        let retried: AppState =
            serde_json::from_slice(&fs::read(dir.join(STATE_FILE_NAME)).unwrap()).unwrap();
        assert_eq!(retried.intensity, 25);
        assert_eq!(mgr.save().unwrap(), SaveStatus::Unchanged);
    }

    #[test]
    fn pause_and_disconnect_invalidate_queued_notifications_even_after_resume() {
        for disconnected in [false, true] {
            let mgr = StateManager::with_data_dir(temp_dir());
            assert!(mgr.activate_persistence());
            mgr.set_monitoring_enabled_and_save(true).unwrap();
            let old_generation = mgr.monitoring_generation();
            assert!(mgr.dispatch_if_monitoring(old_generation, || {}));

            if disconnected {
                mgr.set_claude_disconnected_and_save(true).unwrap();
            } else {
                mgr.set_monitoring_enabled_and_save(false).unwrap();
            }
            assert!(!mgr.dispatch_if_monitoring(old_generation, || panic!("stale dispatch")));
            mgr.set_monitoring_enabled_and_save(true).unwrap();
            assert!(!mgr.dispatch_if_monitoring(old_generation, || panic!("revived dispatch")));
            assert!(mgr.dispatch_if_monitoring(mgr.monitoring_generation(), || {}));
        }
    }

    #[test]
    fn pause_cannot_complete_inside_a_notification_submission() {
        let mgr = Arc::new(StateManager::with_data_dir(temp_dir()));
        assert!(mgr.activate_persistence());
        mgr.set_monitoring_enabled_and_save(true).unwrap();
        let generation = mgr.monitoring_generation();
        let worker = mgr.clone();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let dispatch = std::thread::spawn(move || {
            worker.dispatch_if_monitoring(generation, || {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            })
        });
        started_rx.recv().unwrap();
        // Pause and delivery use this exact mutex. There is no gap between
        // the permission check and submitting the notification to the OS.
        assert!(mgr.state.try_lock().is_err());
        release_tx.send(()).unwrap();
        assert!(dispatch.join().unwrap());
        mgr.set_monitoring_enabled_and_save(false).unwrap();
        assert!(!mgr.dispatch_if_monitoring(generation, || panic!("late dispatch")));
    }

    #[test]
    fn failed_pause_and_successful_history_clear_cancel_old_notification_tickets() {
        let protected = StateManager::with_data_dir(temp_dir());
        protected.state.lock().unwrap().monitoring_enabled = true;
        let generation = protected.monitoring_generation();
        assert_eq!(
            protected.set_monitoring_enabled_and_save(false).unwrap(),
            SaveStatus::Disabled
        );
        assert_ne!(generation, protected.monitoring_generation());
        assert!(!protected.dispatch_if_monitoring(generation, || panic!("failed-pause dispatch")));

        let mgr = StateManager::with_data_dir(temp_dir());
        assert!(mgr.activate_persistence());
        mgr.set_monitoring_enabled_and_save(true).unwrap();
        let generation = mgr.monitoring_generation();
        mgr.clear_activity_and_save().unwrap();
        assert!(!mgr.dispatch_if_monitoring(generation, || panic!("deleted-history dispatch")));
        assert!(mgr.dispatch_if_monitoring(mgr.monitoring_generation(), || {}));
    }

    #[test]
    fn monitoring_preference_is_persisted_and_pause_keeps_onboarding_complete() {
        let dir = temp_dir();
        let mgr = StateManager::with_data_dir(dir.clone());
        assert!(mgr.activate_persistence());
        assert_eq!(
            mgr.monitoring_preference(),
            MonitoringPreference {
                provider: MonitoringProvider::Codex,
                configured: false,
                enabled: false,
                disconnected: false,
            }
        );

        assert_eq!(
            mgr.set_monitoring_enabled_and_save(true).unwrap(),
            SaveStatus::Saved
        );
        assert_eq!(
            mgr.monitoring_preference(),
            MonitoringPreference {
                provider: MonitoringProvider::Codex,
                configured: true,
                enabled: true,
                disconnected: false,
            }
        );

        assert_eq!(
            mgr.set_monitoring_enabled_and_save(false).unwrap(),
            SaveStatus::Saved
        );
        let reloaded = StateManager::with_data_dir(dir);
        assert!(reloaded.activate_persistence());
        assert_eq!(
            reloaded.monitoring_preference(),
            MonitoringPreference {
                provider: MonitoringProvider::Codex,
                configured: true,
                enabled: false,
                disconnected: false,
            }
        );
    }

    #[test]
    fn contradictory_monitoring_preferences_load_fail_closed() {
        for (configured, disconnected) in [(false, false), (true, true)] {
            let dir = temp_dir();
            let state = AppState {
                monitoring_provider: MonitoringProvider::Claude,
                monitoring_configured: configured,
                monitoring_enabled: true,
                claude_disconnected: disconnected,
                ..AppState::default()
            };
            fs::write(
                dir.join(STATE_FILE_NAME),
                serde_json::to_vec_pretty(&state).unwrap(),
            )
            .unwrap();

            let mgr = StateManager::with_data_dir(dir);
            assert!(mgr.activate_persistence());
            let preference = mgr.monitoring_preference();
            assert!(!preference.enabled);
            assert_eq!(preference.configured, configured);
            assert_eq!(preference.disconnected, disconnected);
        }
    }

    #[test]
    fn pausing_settles_active_time_and_late_stop_cannot_resume_it() {
        let dir = temp_dir();
        let mgr = StateManager::with_data_dir(dir);
        assert!(mgr.activate_persistence());
        assert_eq!(
            mgr.set_monitoring_enabled_and_save(true).unwrap(),
            SaveStatus::Saved
        );
        let submit = mgr
            .record_event_when_enabled(
                ActivityEventKind::UserPromptSubmit,
                Some("source-a"),
                Some("turn-a"),
            )
            .unwrap();
        assert!(submit.accepted);

        assert_eq!(
            mgr.set_monitoring_enabled_and_save(false).unwrap(),
            SaveStatus::Saved
        );
        let settled_active_ms = {
            let state = mgr.state.lock().unwrap();
            let session = state.current_session.as_ref().unwrap();
            assert!(session.in_flight.is_empty());
            assert!(session.active_segment_started_at.is_none());
            session.active_ms
        };

        let late_stop = mgr.record_event_when_enabled(
            ActivityEventKind::Stop,
            Some("source-a"),
            Some("turn-a"),
        );
        assert!(late_stop.is_none());
        let state = mgr.state.lock().unwrap();
        let session = state.current_session.as_ref().unwrap();
        assert_eq!(session.active_ms, settled_active_ms);
        assert!(session.in_flight.is_empty());
        assert!(session.active_segment_started_at.is_none());
    }

    #[test]
    fn pause_clears_a_recovered_turn_even_when_its_segment_start_is_missing() {
        let dir = temp_dir();
        let mgr = StateManager::with_data_dir(dir);
        assert!(mgr.activate_persistence());
        assert_eq!(
            mgr.set_monitoring_enabled_and_save(true).unwrap(),
            SaveStatus::Saved
        );
        {
            let mut state = mgr.state.lock().unwrap();
            state.current_session = Some(SessionState {
                start_time: now_ms(),
                in_flight: vec![InFlightTurn {
                    source_id: Some("source-a".into()),
                    turn_id: Some("turn-a".into()),
                    started_at: now_ms(),
                    ..InFlightTurn::default()
                }],
                active_segment_started_at: None,
                ..SessionState::default()
            });
            mgr.mark_dirty();
        }

        assert_eq!(
            mgr.set_monitoring_enabled_and_save(false).unwrap(),
            SaveStatus::Saved
        );
        let state = mgr.state.lock().unwrap();
        let session = state.current_session.as_ref().unwrap();
        assert!(session.in_flight.is_empty());
        assert!(session.active_segment_started_at.is_none());
    }

    #[test]
    fn disconnect_is_durable_and_reconnect_does_not_resume_monitoring() {
        let dir = temp_dir();
        let mgr = StateManager::with_data_dir(dir.clone());
        assert!(mgr.activate_persistence());
        mgr.state.lock().unwrap().monitoring_provider = MonitoringProvider::Claude;
        assert_eq!(
            mgr.set_monitoring_enabled_and_save(true).unwrap(),
            SaveStatus::Saved
        );
        let _ = mgr.record_event_when_enabled(
            ActivityEventKind::UserPromptSubmit,
            Some("source-a"),
            Some("turn-a"),
        );

        assert_eq!(
            mgr.set_claude_disconnected_and_save(true).unwrap(),
            SaveStatus::Saved
        );
        assert_eq!(
            mgr.monitoring_preference(),
            MonitoringPreference {
                provider: MonitoringProvider::Claude,
                configured: true,
                enabled: false,
                disconnected: true,
            }
        );
        assert!(mgr
            .record_event_when_enabled(ActivityEventKind::Stop, Some("source-a"), Some("turn-a"))
            .is_none());

        let reloaded = StateManager::with_data_dir(dir);
        assert!(reloaded.activate_persistence());
        assert_eq!(
            reloaded.monitoring_preference(),
            MonitoringPreference {
                provider: MonitoringProvider::Claude,
                configured: true,
                enabled: false,
                disconnected: true,
            }
        );
        assert_eq!(
            reloaded.set_claude_disconnected_and_save(false).unwrap(),
            SaveStatus::Saved
        );
        assert_eq!(
            reloaded.monitoring_preference(),
            MonitoringPreference {
                provider: MonitoringProvider::Claude,
                configured: true,
                enabled: false,
                disconnected: false,
            }
        );
    }

    #[test]
    fn explicit_inactive_gaps_are_excluded_and_keep_the_five_minute_rule() {
        const START: i64 = 1_750_000_000_000;
        const ACTIVE_MS: i64 = 10 * 60_000;

        for disconnected in [false, true] {
            for gap in [RESTORATIVE_BREAK_MS - 1, RESTORATIVE_BREAK_MS] {
                let dir = temp_dir();
                let mgr = StateManager::with_data_dir(dir.clone());
                assert!(mgr.activate_persistence());
                assert_eq!(
                    mgr.set_monitoring_enabled_and_save_at(true, START).unwrap(),
                    SaveStatus::Saved
                );
                assert!(
                    mgr.record_event_at(
                        ActivityEventKind::UserPromptSubmit,
                        Some("source-a"),
                        Some("turn-a"),
                        START,
                    )
                    .accepted
                );
                {
                    let mut state = mgr.state.lock().unwrap();
                    state
                        .extra
                        .insert("future_boundary".into(), serde_json::json!("kept"));
                    mgr.mark_dirty();
                }

                let boundary = START + ACTIVE_MS;
                let save = if disconnected {
                    mgr.set_claude_disconnected_and_save_at(true, boundary)
                } else {
                    mgr.set_monitoring_enabled_and_save_at(false, boundary)
                };
                assert_eq!(save.unwrap(), SaveStatus::Saved);
                assert_eq!(
                    mgr.state.lock().unwrap().monitoring_inactive_since,
                    Some(boundary)
                );

                // The explicit boundary is persisted, not merely held by the
                // current process, so a restart cannot reintroduce the gap.
                drop(mgr);
                let mgr = StateManager::with_data_dir(dir);
                assert!(mgr.activate_persistence());
                assert_eq!(
                    mgr.state.lock().unwrap().monitoring_inactive_since,
                    Some(boundary)
                );
                if disconnected {
                    assert_eq!(
                        mgr.set_claude_disconnected_and_save_at(false, boundary)
                            .unwrap(),
                        SaveStatus::Saved
                    );
                }
                assert_eq!(
                    mgr.set_monitoring_enabled_and_save_at(true, boundary)
                        .unwrap(),
                    SaveStatus::Saved
                );

                let resumed_at = boundary + gap;
                assert!(
                    mgr.record_event_at(
                        ActivityEventKind::UserPromptSubmit,
                        Some("source-a"),
                        Some("turn-b"),
                        resumed_at,
                    )
                    .accepted
                );
                let state = mgr.state.lock().unwrap();
                let session = state.current_session.as_ref().unwrap();
                assert_eq!(
                    session.active_ms, ACTIVE_MS as u64,
                    "explicitly disabled time must never be counted as work"
                );
                assert_eq!(state.monitoring_inactive_since, None);
                assert_eq!(
                    state.extra.get("future_boundary"),
                    Some(&serde_json::json!("kept"))
                );
                if gap < RESTORATIVE_BREAK_MS {
                    assert_eq!(session.continuous_active_ms, ACTIVE_MS as u64);
                    assert_eq!(session.last_break_duration_ms, None);
                    assert!(!session.suppress_reminders_until_idle);
                } else {
                    assert_eq!(session.continuous_active_ms, 0);
                    assert_eq!(session.last_break_duration_ms, Some(gap));
                    assert!(session.suppress_reminders_until_idle);
                }
            }
        }
    }

    #[test]
    fn failed_monitoring_preference_save_rolls_back_before_retry() {
        let dir = temp_dir();
        let state_path = dir.join(STATE_FILE_NAME);
        let parked_state = dir.join("state.json.parked-for-monitoring-test");
        let mgr = StateManager::with_data_dir(dir.clone());
        assert!(mgr.activate_persistence());
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);

        fs::rename(&state_path, &parked_state).unwrap();
        fs::create_dir(&state_path).unwrap();
        assert!(mgr.set_monitoring_enabled_and_save(true).is_err());
        assert_eq!(
            mgr.monitoring_preference(),
            MonitoringPreference {
                provider: MonitoringProvider::Codex,
                configured: false,
                enabled: false,
                disconnected: false,
            }
        );

        fs::remove_dir(&state_path).unwrap();
        fs::rename(&parked_state, &state_path).unwrap();
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);
        let saved: AppState =
            serde_json::from_slice(&fs::read(dir.join(STATE_FILE_NAME)).unwrap()).unwrap();
        assert!(!saved.monitoring_configured);
        assert!(!saved.monitoring_enabled);
    }

    #[test]
    fn failed_pause_save_stays_disabled_in_memory_and_retries_durably() {
        const START: i64 = 1_750_000_000_000;
        const PAUSED_AT: i64 = START + 10 * 60_000;

        let dir = temp_dir();
        let state_path = dir.join(STATE_FILE_NAME);
        let parked_state = dir.join("state.json.parked-for-failed-pause-test");
        let mgr = StateManager::with_data_dir(dir.clone());
        assert!(mgr.activate_persistence());
        assert_eq!(
            mgr.set_monitoring_enabled_and_save_at(true, START).unwrap(),
            SaveStatus::Saved
        );
        assert!(
            mgr.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some("source-a"),
                Some("turn-a"),
                START,
            )
            .accepted
        );

        fs::rename(&state_path, &parked_state).unwrap();
        fs::create_dir(&state_path).unwrap();
        assert!(mgr
            .set_monitoring_enabled_and_save_at(false, PAUSED_AT)
            .is_err());

        // Consent withdrawal wins over disk availability. The active turn is
        // settled once and no new event can enter while persistence retries.
        assert!(!mgr.monitoring_preference().enabled);
        assert!(mgr.dirty.load(Ordering::Acquire));
        assert!(mgr
            .record_event_when_enabled(
                ActivityEventKind::UserPromptSubmit,
                Some("source-a"),
                Some("turn-b"),
            )
            .is_none());
        {
            let state = mgr.state.lock().unwrap();
            let session = state.current_session.as_ref().unwrap();
            assert!(session.in_flight.is_empty());
            assert_eq!(session.active_ms, 10 * 60_000);
            assert_eq!(state.monitoring_inactive_since, Some(PAUSED_AT));
        }

        fs::remove_dir(&state_path).unwrap();
        fs::rename(&parked_state, &state_path).unwrap();
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);
        let saved: AppState = serde_json::from_slice(&fs::read(state_path).unwrap()).unwrap();
        assert!(!saved.monitoring_enabled);
        assert_eq!(saved.monitoring_inactive_since, Some(PAUSED_AT));
    }

    #[test]
    fn failed_disconnect_falls_back_to_pause_and_failed_reconnect_rolls_back() {
        const START: i64 = 1_750_000_000_000;
        const DISCONNECTED_AT: i64 = START + 10 * 60_000;

        let dir = temp_dir();
        let state_path = dir.join(STATE_FILE_NAME);
        let parked_disconnect = dir.join("state.json.parked-for-failed-disconnect-test");
        let parked_reconnect = dir.join("state.json.parked-for-failed-reconnect-test");
        let mgr = StateManager::with_data_dir(dir.clone());
        assert!(mgr.activate_persistence());
        mgr.state.lock().unwrap().monitoring_provider = MonitoringProvider::Claude;
        assert_eq!(
            mgr.set_monitoring_enabled_and_save_at(true, START).unwrap(),
            SaveStatus::Saved
        );
        assert!(
            mgr.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some("source-a"),
                Some("turn-a"),
                START,
            )
            .accepted
        );

        fs::rename(&state_path, &parked_disconnect).unwrap();
        fs::create_dir(&state_path).unwrap();
        assert!(mgr
            .set_claude_disconnected_and_save_at(true, DISCONNECTED_AT)
            .is_err());

        let preference = mgr.monitoring_preference();
        assert!(!preference.enabled);
        assert!(
            !preference.disconnected,
            "hooks were not removed, so setup may remain Ready"
        );
        assert!(mgr.dirty.load(Ordering::Acquire));
        assert!(mgr
            .record_event_when_enabled(
                ActivityEventKind::UserPromptSubmit,
                Some("source-a"),
                Some("turn-b"),
            )
            .is_none());
        {
            let state = mgr.state.lock().unwrap();
            let session = state.current_session.as_ref().unwrap();
            assert!(session.in_flight.is_empty());
            assert_eq!(session.active_ms, 10 * 60_000);
            assert_eq!(state.monitoring_inactive_since, Some(DISCONNECTED_AT));
        }

        fs::remove_dir(&state_path).unwrap();
        fs::rename(&parked_disconnect, &state_path).unwrap();
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);
        let saved: AppState = serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
        assert!(!saved.monitoring_enabled);
        assert!(!saved.claude_disconnected);
        assert_eq!(saved.monitoring_inactive_since, Some(DISCONNECTED_AT));

        // Reconnect is the opposite safety direction: if clearing the durable
        // disconnect cannot be saved, remain disconnected.
        assert_eq!(
            mgr.set_claude_disconnected_and_save_at(true, DISCONNECTED_AT)
                .unwrap(),
            SaveStatus::Saved
        );
        fs::rename(&state_path, &parked_reconnect).unwrap();
        fs::create_dir(&state_path).unwrap();
        assert!(mgr
            .set_claude_disconnected_and_save_at(false, DISCONNECTED_AT)
            .is_err());
        assert!(mgr.monitoring_preference().disconnected);

        fs::remove_dir(&state_path).unwrap();
        fs::rename(&parked_reconnect, &state_path).unwrap();
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);
        let saved: AppState = serde_json::from_slice(&fs::read(state_path).unwrap()).unwrap();
        assert!(saved.claude_disconnected);
        assert!(!saved.monitoring_enabled);
    }

    #[test]
    fn protected_persistence_still_fails_closed_to_pause() {
        const START: i64 = 1_750_000_000_000;
        const BOUNDARY: i64 = START + 60_000;

        for requested_disconnect in [false, true] {
            let mgr = StateManager::with_data_dir(temp_dir());
            {
                let mut state = mgr.state.lock().unwrap();
                state.monitoring_configured = true;
                state.monitoring_enabled = true;
            }
            assert!(
                mgr.record_event_at(
                    ActivityEventKind::UserPromptSubmit,
                    Some("source-a"),
                    Some("turn-a"),
                    START,
                )
                .accepted
            );

            let result = if requested_disconnect {
                mgr.set_claude_disconnected_and_save_at(true, BOUNDARY)
            } else {
                mgr.set_monitoring_enabled_and_save_at(false, BOUNDARY)
            };
            assert_eq!(result.unwrap(), SaveStatus::Disabled);

            let preference = mgr.monitoring_preference();
            assert!(!preference.enabled);
            assert!(
                !preference.disconnected,
                "an unpersisted Disconnect must be reported only as Pause"
            );
            assert!(mgr.dirty.load(Ordering::Acquire));
            assert!(mgr
                .record_event_when_enabled(
                    ActivityEventKind::UserPromptSubmit,
                    Some("source-a"),
                    Some("turn-b"),
                )
                .is_none());
            let state = mgr.state.lock().unwrap();
            assert_eq!(state.monitoring_inactive_since, Some(BOUNDARY));
            assert!(state.current_session.as_ref().unwrap().in_flight.is_empty());
        }
    }

    #[test]
    fn clearing_activity_preserves_preferences_and_future_fields() {
        let dir = temp_dir();
        let mgr = StateManager::with_data_dir(dir.clone());
        assert!(mgr.activate_persistence());
        assert_eq!(
            mgr.set_monitoring_enabled_and_save(true).unwrap(),
            SaveStatus::Saved
        );
        assert_eq!(mgr.set_intensity_and_save(73).unwrap(), SaveStatus::Saved);
        mgr.record_interaction();
        mgr.close_current_session();
        {
            let mut state = mgr.state.lock().unwrap();
            state.monitoring_inactive_since = Some(now_ms());
            state.extra.insert("future".into(), serde_json::json!(42));
            state
                .today
                .extra
                .insert("future_day".into(), serde_json::json!("kept"));
            mgr.mark_dirty();
        }
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);

        assert_eq!(mgr.clear_activity_and_save().unwrap(), SaveStatus::Saved);
        let state = mgr.state.lock().unwrap();
        assert!(state.current_session.is_none());
        assert!(state.history.is_empty());
        assert!(state.last_session_summary.is_none());
        assert_eq!(state.today.active_ms, 0);
        assert_eq!(state.today.total_minutes, 0);
        assert_eq!(state.today.sessions, 0);
        assert_eq!(
            state.today.extra.get("future_day"),
            Some(&serde_json::json!("kept"))
        );
        assert_eq!(state.intensity, 73);
        assert!(state.monitoring_configured);
        assert!(state.monitoring_enabled);
        assert_eq!(state.monitoring_inactive_since, None);
        assert_eq!(state.extra.get("future"), Some(&serde_json::json!(42)));
    }

    #[cfg(unix)]
    #[test]
    fn state_save_is_private_and_preserves_existing_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let new_dir = temp_dir();
        let new_mgr = StateManager::with_data_dir(new_dir.clone());
        assert!(new_mgr.activate_persistence());
        assert_eq!(new_mgr.save().unwrap(), SaveStatus::Saved);
        assert_eq!(
            fs::metadata(new_dir.join("state.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );

        let existing_dir = temp_dir();
        let existing_path = existing_dir.join("state.json");
        fs::write(
            &existing_path,
            serde_json::to_vec(&AppState::default()).unwrap(),
        )
        .unwrap();
        fs::set_permissions(&existing_path, fs::Permissions::from_mode(0o640)).unwrap();
        let existing_mgr = StateManager::with_data_dir(existing_dir);
        assert!(existing_mgr.activate_persistence());
        existing_mgr.set_intensity(51);
        assert_eq!(existing_mgr.save().unwrap(), SaveStatus::Saved);
        assert_eq!(
            fs::metadata(existing_path).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    #[test]
    fn closing_an_inverted_session_never_creates_huge_totals() {
        let mut state = AppState {
            current_session: Some(SessionState {
                start_time: 2_000,
                interaction_count: 1,
                recent_interactions: vec![1_000],
                last_reminder_time: None,
                extra: serde_json::Map::new(),
                ..SessionState::default()
            }),
            ..AppState::default()
        };

        let summary = close_session(&mut state).unwrap();

        assert_eq!(summary.duration_minutes, 0);
        assert_eq!(state.today.total_minutes, 0);
        assert_eq!(state.today.sessions, 0);
    }

    #[test]
    fn missing_fields_migrate_without_losing_accumulated_state() {
        let dir = temp_dir();
        let state_file = dir.join("state.json");
        fs::write(
            &state_file,
            r#"{
                "current_session": {
                    "start_time": 1000,
                    "interaction_count": 4
                },
                "today": {
                    "date": "2024-01-02",
                    "total_minutes": 137,
                    "sessions": 9
                },
                "history": [{
                    "start_time": 10,
                    "end_time": 70,
                    "duration_minutes": 1,
                    "date": "2024-01-01"
                }]
            }"#,
        )
        .unwrap();

        let mgr = StateManager::with_data_dir(dir);
        assert!(mgr.activate_persistence());
        let state = mgr.state.lock().unwrap();
        assert_eq!(state.today.total_minutes, 137);
        assert_eq!(state.today.sessions, 9);
        assert_eq!(state.history.len(), 2);
        assert_eq!(state.history[0].duration_minutes, 1);
        assert_eq!(state.history[0].interaction_count, 0);
        assert_eq!(state.history[1].duration_minutes, 0);
        assert_eq!(state.history[1].interaction_count, 4);
        assert!(state.current_session.is_none());
        assert_eq!(state.today.active_ms, 137 * 60_000);
        assert_eq!(state.intensity, 50);
    }

    #[test]
    fn malformed_state_is_preserved_in_recoverable_backup_before_save() {
        let dir = temp_dir();
        let state_file = dir.join("state.json");
        let malformed = b"{\"today\": \xff broken json";
        fs::write(&state_file, malformed).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&state_file, fs::Permissions::from_mode(0o600)).unwrap();
        }

        let mgr = StateManager::with_data_dir(dir.clone());
        assert_eq!(fs::read(&state_file).unwrap(), malformed);
        assert!(corrupt_backups(&dir).is_empty());
        assert!(mgr.activate_persistence());
        mgr.record_interaction();
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);

        let backups = corrupt_backups(&dir);
        assert_eq!(backups.len(), 1, "damaged state should be quarantined once");
        assert_eq!(fs::read(&backups[0]).unwrap(), malformed);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&backups[0]).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert_ne!(fs::read(&state_file).unwrap(), malformed);
    }

    #[test]
    fn corrupt_connection_intent_requires_explicit_recovery_across_restarts() {
        for disconnect in [true, false] {
            let dir = temp_dir();
            let path = dir.join(STATE_FILE_NAME);
            let original = br#"{"codex_disconnected":true,"monitoring_enabled":"#;
            fs::write(&path, original).unwrap();
            {
                let first = StateManager::with_data_dir(dir.clone());
                assert!(first.activate_persistence());
                assert!(!first.codex_auto_setup_allowed());
                // Even a crash before the recovery marker is saved must not
                // cause a subsequent launch to look like a clean install.
                assert_eq!(fs::read(&path).unwrap(), original);
            }
            for _ in 0..2 {
                let next = StateManager::with_data_dir(dir.clone());
                assert!(next.activate_persistence());
                next.activate_codex_and_save().unwrap();
                assert!(!next.codex_auto_setup_allowed());
                assert!(!next.monitoring_preference().enabled);
            }
            let repair = StateManager::with_data_dir(dir.clone());
            assert!(repair.activate_persistence());
            assert_eq!(
                repair.set_codex_disconnected_and_save(disconnect).unwrap(),
                SaveStatus::Saved
            );
            let restored = StateManager::with_data_dir(dir);
            assert!(restored.activate_persistence());
            assert!(restored.codex_auto_setup_allowed());
            assert_eq!(restored.monitoring_preference().disconnected, disconnect);
            assert!(!restored.monitoring_preference().enabled);
        }
    }

    #[test]
    fn missing_codex_intent_is_not_consent_to_reinstall_or_monitor() {
        let dir = temp_dir();
        let value = serde_json::json!({
            "schema_version": CURRENT_SCHEMA_VERSION,
            "monitoring_provider": "codex",
            "monitoring_configured": true,
            "monitoring_enabled": true,
            "intensity": 73
        });
        fs::write(
            dir.join(STATE_FILE_NAME),
            serde_json::to_vec(&value).unwrap(),
        )
        .unwrap();
        for _ in 0..2 {
            let mgr = StateManager::with_data_dir(dir.clone());
            assert!(mgr.activate_persistence());
            mgr.activate_codex_and_save().unwrap();
            assert!(!mgr.codex_auto_setup_allowed());
            assert!(!mgr.monitoring_preference().enabled);
            assert_eq!(mgr.state.lock().unwrap().intensity, 73);
        }
    }

    #[test]
    fn quarantine_failure_disables_save_and_keeps_original_bytes() {
        let dir = temp_dir();
        let state_file = dir.join("state.json");
        let malformed = b"{ definitely not valid json";
        fs::write(&state_file, malformed).unwrap();

        let directory = StateDirectory::open(&dir).unwrap();
        let loaded = StateManager::load_from_directory_with_quarantine(
            &directory,
            |_directory, _state_file| false,
        );
        assert!(!loaded.persistence_enabled);
        let mgr = StateManager {
            state: Mutex::new(loaded.state),
            data_dir: dir.clone(),
            state_directory: Mutex::new(None),
            persistence_enabled: AtomicBool::new(loaded.persistence_enabled),
            dirty: AtomicBool::new(false),
            save_failure_reported: AtomicBool::new(false),
            monitoring_generation: AtomicU64::new(0),
            codex_connection: Mutex::default(),
        };

        mgr.record_interaction();
        assert_eq!(mgr.save().unwrap(), SaveStatus::Disabled);

        assert_eq!(fs::read(&state_file).unwrap(), malformed);
        assert!(!dir.join("state.json.tmp").exists());
    }

    #[cfg(unix)]
    #[test]
    fn activation_rejects_symlinked_data_directory_without_touching_target() {
        use std::os::unix::fs::symlink;

        let root = temp_dir();
        let external_dir = root.join("external");
        let linked_dir = root.join("linked-state");
        fs::create_dir(&external_dir).unwrap();
        let external_state = external_dir.join("state.json");
        let sentinel = b"external state must not be read or replaced";
        fs::write(&external_state, sentinel).unwrap();
        symlink(&external_dir, &linked_dir).unwrap();

        let mgr = StateManager::with_data_dir(linked_dir);
        assert!(!mgr.activate_persistence());
        mgr.record_interaction();
        assert_eq!(mgr.save().unwrap(), SaveStatus::Disabled);
        assert_eq!(fs::read(external_state).unwrap(), sentinel);
    }

    #[cfg(unix)]
    #[test]
    fn activation_rejects_symlinked_state_file_without_reading_or_touching_target() {
        use std::os::unix::fs::symlink;

        let root = temp_dir();
        let data_dir = root.join("active-state");
        fs::create_dir(&data_dir).unwrap();
        let external_state = root.join("external-state.json");
        let external_bytes = serde_json::to_vec(&AppState {
            intensity: 99,
            ..AppState::default()
        })
        .unwrap();
        fs::write(&external_state, &external_bytes).unwrap();
        symlink(&external_state, data_dir.join(STATE_FILE_NAME)).unwrap();

        let mgr = StateManager::with_data_dir(data_dir);
        assert!(!mgr.activate_persistence());
        assert_eq!(mgr.state.lock().unwrap().intensity, 50);
        mgr.set_intensity(20);
        assert_eq!(mgr.save().unwrap(), SaveStatus::Disabled);
        assert_eq!(fs::read(external_state).unwrap(), external_bytes);
    }

    #[cfg(unix)]
    #[test]
    fn load_and_quarantine_stay_on_bound_directory_after_path_replacement() {
        use std::os::unix::fs::symlink;

        let root = temp_dir();
        let data_dir = root.join("active-state");
        fs::create_dir(&data_dir).unwrap();
        let malformed = b"{ original malformed state";
        fs::write(data_dir.join(STATE_FILE_NAME), malformed).unwrap();

        // This is the activation boundary: once opened, no sensitive state
        // operation is allowed to resolve `data_dir` again.
        let directory = StateDirectory::open(&data_dir).unwrap();

        let original_dir = root.join("original-state");
        fs::rename(&data_dir, &original_dir).unwrap();
        let external_dir = root.join("external-target");
        fs::create_dir(&external_dir).unwrap();
        let external_state = external_dir.join(STATE_FILE_NAME);
        let external_bytes = serde_json::to_vec(&AppState {
            intensity: 99,
            ..AppState::default()
        })
        .unwrap();
        fs::write(&external_state, &external_bytes).unwrap();
        symlink(&external_dir, &data_dir).unwrap();

        let loaded = StateManager::load_from_directory(&directory);
        assert!(loaded.persistence_enabled);
        assert_eq!(loaded.state.intensity, 50);
        assert_eq!(fs::read(&external_state).unwrap(), external_bytes);
        assert_eq!(
            fs::read(original_dir.join(STATE_FILE_NAME)).unwrap(),
            malformed
        );
        let backups = corrupt_backups(&original_dir);
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read(&backups[0]).unwrap(), malformed);
    }

    #[cfg(unix)]
    #[test]
    fn save_stays_on_bound_directory_after_runtime_symlink_replacement() {
        use std::os::unix::fs::symlink;

        let root = temp_dir();
        let data_dir = root.join("active-state");
        fs::create_dir(&data_dir).unwrap();
        let mgr = StateManager::with_data_dir(data_dir.clone());
        assert!(mgr.activate_persistence());
        mgr.set_intensity(25);
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);

        let original_dir = root.join("original-state");
        fs::rename(&data_dir, &original_dir).unwrap();
        let external_dir = root.join("external-target");
        fs::create_dir(&external_dir).unwrap();
        let external_state = external_dir.join("state.json");
        let sentinel = b"external target must remain unchanged";
        fs::write(&external_state, sentinel).unwrap();
        symlink(&external_dir, &data_dir).unwrap();

        mgr.set_intensity(90);
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);
        assert!(!mgr.dirty.load(Ordering::Acquire));
        assert_eq!(fs::read(&external_state).unwrap(), sentinel);

        let saved: AppState =
            serde_json::from_slice(&fs::read(original_dir.join("state.json")).unwrap()).unwrap();
        assert_eq!(saved.intensity, 90);
    }

    #[cfg(unix)]
    #[test]
    fn save_stays_on_bound_directory_after_runtime_real_directory_replacement() {
        let root = temp_dir();
        let data_dir = root.join("active-state");
        fs::create_dir(&data_dir).unwrap();
        let mgr = StateManager::with_data_dir(data_dir.clone());
        assert!(mgr.activate_persistence());
        mgr.set_intensity(30);
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);

        let original_dir = root.join("original-state");
        fs::rename(&data_dir, &original_dir).unwrap();
        fs::create_dir(&data_dir).unwrap();
        let replacement_state = data_dir.join("state.json");
        let sentinel = b"replacement directory must remain unchanged";
        fs::write(&replacement_state, sentinel).unwrap();

        mgr.set_intensity(95);
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);
        assert!(!mgr.dirty.load(Ordering::Acquire));
        assert_eq!(fs::read(replacement_state).unwrap(), sentinel);

        let saved: AppState =
            serde_json::from_slice(&fs::read(original_dir.join("state.json")).unwrap()).unwrap();
        assert_eq!(saved.intensity, 95);
    }

    #[test]
    fn read_error_is_not_treated_as_missing_state() {
        let dir = temp_dir();
        let state_path = dir.join("state.json");
        fs::create_dir(&state_path).unwrap();
        let sentinel = state_path.join("keep-me");
        fs::write(&sentinel, b"original data").unwrap();

        let mgr = StateManager::with_data_dir(dir.clone());
        assert!(!mgr.activate_persistence());
        assert!(!mgr.codex_auto_setup_allowed());
        mgr.record_interaction();
        assert_eq!(mgr.save().unwrap(), SaveStatus::Disabled);

        assert!(state_path.is_dir());
        assert_eq!(fs::read(sentinel).unwrap(), b"original data");
        assert!(!dir.join("state.json.tmp").exists());
    }

    #[test]
    fn check_and_close_stale_closes_only_stale() {
        let mgr = StateManager::with_data_dir(temp_dir());
        mgr.record_interaction();

        // Fresh session: should not close.
        assert!(mgr.check_and_close_stale().is_none());
        assert!(mgr.get_stats().is_some());

        // Make it stale.
        {
            let mut s = mgr.state.lock().unwrap();
            if let Some(ref mut session) = s.current_session {
                let old = now_ms() - STALE_MS - 1000;
                session.recent_interactions = vec![old];
                session.last_all_idle_at = Some(old);
            }
        }
        assert!(mgr.check_and_close_stale().is_some());
        assert!(mgr.get_stats().is_none());
    }

    #[test]
    fn get_stats_caps_duration_when_stale() {
        let mgr = StateManager::with_data_dir(temp_dir());
        mgr.record_interaction();
        // Backdate so the computed duration would be large,
        // but the cap should stop it at the last interaction.
        {
            let mut s = mgr.state.lock().unwrap();
            if let Some(ref mut session) = s.current_session {
                let start = now_ms() - 2 * STALE_MS;
                let last = now_ms() - STALE_MS - 1000;
                session.start_time = start;
                session.recent_interactions = vec![last];
            }
        }
        let stats = mgr.get_stats().unwrap();
        // duration should be capped at (last - start), not (now - start).
        let expected_max = (STALE_MS / 60000) as u32 + 1;
        assert!(
            stats.duration_minutes <= expected_max,
            "duration {} should be capped near {}",
            stats.duration_minutes,
            expected_max
        );
    }

    #[test]
    fn valid_existing_state_stays_clean_after_activation() {
        let dir = temp_dir();
        let state_path = dir.join(STATE_FILE_NAME);
        let original = serde_json::to_vec_pretty(&AppState::default()).unwrap();
        fs::write(&state_path, &original).unwrap();

        let mgr = StateManager::with_data_dir(dir);
        assert!(mgr.activate_persistence());
        assert!(!mgr.dirty.load(Ordering::Acquire));
        assert_eq!(mgr.save().unwrap(), SaveStatus::Unchanged);
        assert_eq!(fs::read(state_path).unwrap(), original);
    }

    #[test]
    fn current_schema_without_inactive_boundary_stays_compatible_and_clean() {
        let dir = temp_dir();
        let state_path = dir.join(STATE_FILE_NAME);
        let mut value = serde_json::to_value(AppState::default()).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .remove("monitoring_inactive_since");
        let original = serde_json::to_vec_pretty(&value).unwrap();
        fs::write(&state_path, &original).unwrap();

        let mgr = StateManager::with_data_dir(dir);
        assert!(mgr.activate_persistence());
        assert_eq!(mgr.state.lock().unwrap().monitoring_inactive_since, None);
        assert!(!mgr.dirty.load(Ordering::Acquire));
        assert_eq!(mgr.save().unwrap(), SaveStatus::Unchanged);
        assert_eq!(fs::read(state_path).unwrap(), original);
    }

    #[test]
    fn unversioned_v1_state_is_migrated_once_to_active_time() {
        let dir = temp_dir();
        let state_path = dir.join(STATE_FILE_NAME);
        let value = serde_json::json!({
            "current_session": null,
            "today": { "date": today_str(), "total_minutes": 17, "sessions": 2 },
            "last_session_summary": null,
            "history": [],
            "intensity": 50
        });
        let original = serde_json::to_vec_pretty(&value).unwrap();
        fs::write(&state_path, &original).unwrap();

        let mgr = StateManager::with_data_dir(dir);
        assert!(mgr.activate_persistence());
        assert_eq!(
            mgr.state.lock().unwrap().schema_version,
            CURRENT_SCHEMA_VERSION
        );
        assert_eq!(mgr.state.lock().unwrap().today.active_ms, 17 * 60_000);
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);
        assert_ne!(fs::read(state_path).unwrap(), original);
    }

    #[test]
    fn newer_schema_is_read_only_and_never_rewritten() {
        let dir = temp_dir();
        let state_path = dir.join(STATE_FILE_NAME);
        let future_version = CURRENT_SCHEMA_VERSION.saturating_add(1);
        let value = serde_json::json!({
            "schema_version": future_version,
            "monitoring_provider": "codex",
            "monitoring_configured": true,
            "monitoring_enabled": true,
            "current_session": null,
            "today": { "date": today_str(), "total_minutes": 23, "sessions": 3 },
            "last_session_summary": null,
            "history": [],
            "intensity": 50,
            "future_top": { "must": "not be rewritten" }
        });
        let original = serde_json::to_vec_pretty(&value).unwrap();
        fs::write(&state_path, &original).unwrap();

        let mgr = StateManager::with_data_dir(dir);
        assert!(!mgr.activate_persistence());
        assert!(!mgr.codex_auto_setup_allowed());
        assert!(!mgr.monitoring_preference().enabled);
        assert_eq!(mgr.get_today_total(), 23);
        mgr.record_interaction();
        assert_eq!(mgr.save().unwrap(), SaveStatus::Disabled);
        assert_eq!(fs::read(state_path).unwrap(), original);
    }

    #[test]
    fn incompatible_newer_schema_is_left_completely_untouched() {
        let dir = temp_dir();
        let state_path = dir.join(STATE_FILE_NAME);
        let value = serde_json::json!({
            "schema_version": u64::from(CURRENT_SCHEMA_VERSION) + 1,
            "current_session": { "new_shape": true },
            "today": "a future representation",
            "history": { "new_shape": [] },
            "intensity": { "new_shape": 50 },
            "future_top": { "must": "not be quarantined or rewritten" }
        });
        let original = serde_json::to_vec_pretty(&value).unwrap();
        fs::write(&state_path, &original).unwrap();

        let mgr = StateManager::with_data_dir(dir.clone());
        assert!(!mgr.activate_persistence());
        assert!(!mgr.codex_auto_setup_allowed());
        mgr.record_interaction();
        assert_eq!(mgr.save().unwrap(), SaveStatus::Disabled);
        assert_eq!(fs::read(state_path).unwrap(), original);
        assert!(corrupt_backups(&dir).is_empty());
    }

    #[test]
    fn unknown_fields_survive_an_event_and_save_at_every_persisted_level() {
        let dir = temp_dir();
        let state_path = dir.join(STATE_FILE_NAME);
        let now = now_ms();
        let value = serde_json::json!({
            "schema_version": CURRENT_SCHEMA_VERSION,
            "current_session": {
                "start_time": now.saturating_sub(1_000),
                "interaction_count": 3,
                "recent_interactions": [now.saturating_sub(500)],
                "last_reminder_time": null,
                "future_session": { "token": "session-kept" }
            },
            "today": {
                "date": today_str(),
                "total_minutes": 12,
                "active_ms": 12 * 60_000,
                "sessions": 2,
                "future_day": ["day-kept"]
            },
            "last_session_summary": {
                "start_time": 1_000,
                "end_time": 61_000,
                "duration_minutes": 1,
                "interaction_count": 2,
                "date": "2024-01-01",
                "future_last_summary": true
            },
            "history": [{
                "start_time": 1_000,
                "end_time": 61_000,
                "duration_minutes": 1,
                "interaction_count": 2,
                "date": "2024-01-01",
                "future_history": { "token": "history-kept" }
            }],
            "intensity": 50,
            "future_top": { "token": "top-kept" }
        });
        fs::write(&state_path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();

        let mgr = StateManager::with_data_dir(dir);
        assert!(mgr.activate_persistence());
        assert!(!mgr.dirty.load(Ordering::Acquire));
        mgr.record_interaction();
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);

        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(state_path).unwrap()).unwrap();
        assert_eq!(saved["future_top"], value["future_top"]);
        assert_eq!(
            saved["current_session"]["future_session"],
            value["current_session"]["future_session"]
        );
        assert_eq!(saved["today"]["future_day"], value["today"]["future_day"]);
        assert_eq!(
            saved["last_session_summary"]["future_last_summary"],
            value["last_session_summary"]["future_last_summary"]
        );
        assert_eq!(
            saved["history"][0]["future_history"],
            value["history"][0]["future_history"]
        );
    }

    #[test]
    fn maximum_interaction_count_saturates_on_the_next_event() {
        let dir = temp_dir();
        let state_path = dir.join(STATE_FILE_NAME);
        let now = now_ms();
        let state = AppState {
            current_session: Some(SessionState {
                start_time: now.saturating_sub(1_000),
                interaction_count: u32::MAX,
                recent_interactions: vec![now],
                last_reminder_time: None,
                extra: serde_json::Map::new(),
                ..SessionState::default()
            }),
            ..AppState::default()
        };
        fs::write(&state_path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();

        let mgr = StateManager::with_data_dir(dir);
        assert!(mgr.activate_persistence());
        mgr.record_interaction();
        assert_eq!(mgr.get_stats().unwrap().interaction_count, u32::MAX);
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);
    }

    #[test]
    fn extreme_runtime_timestamps_do_not_panic_or_create_huge_totals() {
        let mgr = StateManager::with_data_dir(temp_dir());
        {
            let mut state = mgr.state.lock().unwrap();
            state.current_session = Some(SessionState {
                start_time: i64::MIN,
                interaction_count: u32::MAX,
                recent_interactions: vec![i64::MAX],
                last_reminder_time: Some(i64::MAX),
                extra: serde_json::Map::new(),
                ..SessionState::default()
            });
        }

        let stats = mgr.get_stats().unwrap();
        assert_eq!(stats.duration_minutes, 0);
        assert_eq!(stats.today_total_minutes, 0);
        let fatigue = crate::rules::compute_fatigue(&mgr);
        assert!(fatigue.total.is_finite());
        assert_eq!(fatigue.session, 0.0);
        assert!(crate::rules::check_fatigue(&mgr).is_none());
        mgr.record_interaction();
        assert_eq!(mgr.get_stats().unwrap().interaction_count, 1);
        mgr.close_current_session();
        assert_eq!(mgr.state.lock().unwrap().today.total_minutes, 0);

        let overflow_mgr = StateManager::with_data_dir(temp_dir());
        {
            let mut state = overflow_mgr.state.lock().unwrap();
            state.current_session = Some(SessionState {
                start_time: i64::MAX,
                interaction_count: 1,
                recent_interactions: vec![i64::MIN],
                last_reminder_time: None,
                extra: serde_json::Map::new(),
                ..SessionState::default()
            });
        }
        let (is_new, previous) = overflow_mgr.record_interaction();
        assert!(is_new);
        assert_eq!(previous.unwrap().duration_minutes, 0);
        assert_eq!(overflow_mgr.state.lock().unwrap().today.total_minutes, 0);
    }

    #[test]
    fn unsupported_extreme_persisted_timestamps_are_quarantined() {
        let dir = temp_dir();
        let state_path = dir.join(STATE_FILE_NAME);
        let value = serde_json::json!({
            "current_session": {
                "start_time": i64::MIN,
                "interaction_count": 4,
                "recent_interactions": [i64::MAX],
                "last_reminder_time": null
            },
            "today": { "date": today_str(), "total_minutes": 7, "sessions": 2 },
            "last_session_summary": null,
            "history": [],
            "intensity": 50
        });
        let original = serde_json::to_vec_pretty(&value).unwrap();
        fs::write(&state_path, &original).unwrap();

        let mgr = StateManager::with_data_dir(dir.clone());
        assert!(mgr.activate_persistence());
        assert!(mgr.get_stats().is_none());
        assert_eq!(mgr.get_today_total(), 0);
        let backups = corrupt_backups(&dir);
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read(&backups[0]).unwrap(), original);
        assert_eq!(mgr.save().unwrap(), SaveStatus::Saved);
    }
}
