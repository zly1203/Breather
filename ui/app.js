const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const slider = document.getElementById("intensity-slider");
const blobContainer = document.getElementById("blob-container");
const monitoringStatus = document.getElementById("monitoring-status");
const intensitySaveStatus = document.getElementById("intensity-save-status");
const connectCodexButton = document.getElementById("connect-codex");
const startMonitoringButton = document.getElementById("start-monitoring");
const footerLine = document.getElementById("footer-line");
const activityCard = document.getElementById("activity-card");
const intensityGroup = document.getElementById("intensity-group");
const connectionCard = document.getElementById("connection-card");
const connectionCopy = document.getElementById("connection-copy");
const cancelConnectionButton = document.getElementById("cancel-connection");
const openCodexProjectButton = document.getElementById("open-codex-project");
const dashboardView = document.getElementById("dashboard-view");
const supportView = document.getElementById("support-view");
const openSupportButton = document.getElementById("open-support");
const closeSupportButton = document.getElementById("close-support");
const feedbackView = document.getElementById("feedback-view");
const openFeedbackButton = document.getElementById("open-feedback");
const closeFeedbackButton = document.getElementById("close-feedback");
const openFeedbackPageButton = document.getElementById("open-feedback-page");
const copySummaryButton = document.getElementById("copy-summary");
const feedbackSummary = document.getElementById("feedback-summary");
const feedbackNote = document.getElementById("feedback-note");
const copyStatus = document.getElementById("copy-status");
const supportVersion = document.getElementById("support-version");
const supportMonitoring = document.getElementById("support-monitoring");
const supportCodex = document.getElementById("support-codex");
const supportLastSignal = document.getElementById("support-last-signal");
const supportHistory = document.getElementById("support-history");
const supportFeedback = document.getElementById("support-feedback");
const toggleMonitoringButton = document.getElementById("toggle-monitoring");
const toggleLaunchAtLoginButton = document.getElementById("toggle-launch-at-login");
const testNotificationButton = document.getElementById("test-notification");
const repairSetupButton = document.getElementById("repair-setup");
const exportDiagnosticsButton = document.getElementById("export-diagnostics");
const disconnectCodexButton = document.getElementById("disconnect-codex");
const clearHistoryButton = document.getElementById("clear-history");

const sessionValueEl = document.getElementById("session-value");
const interactionsValueEl = document.getElementById("interactions-value");
const todayValueEl = document.getElementById("today-value");

const STATE_MAP = {
  idle:  { blob: "calm" },
  fresh: { blob: "fresh" },
  tired: { blob: "tired" },
};

let currentBlobState = null;
let latestCharacter = "idle";
let blobTransitionTimer = null;
let latestMonitoringState = null;
let pauseNeedsPersistence = false;
let intensityFeedbackTimer = null;
const PAUSE_RESTART_WARNING = "Paused. Keep Breather open for now. If you quit and reopen it, monitoring may turn back on.";
const DISCONNECT_SAVE_FAILED = "Still connected. Paused for now, but the pause wasn’t saved. Keep Breather open.";
const CODEX_REVIEW_INSTRUCTIONS = "Codex Settings → Hooks: trust only Breather’s four hooks. Message a local task. After the reply, click Start monitoring.";
const CODEX_PROJECT_OPENED = "Reload Settings → Hooks. Trust only Breather’s four hooks. Send a local Codex message and wait for the reply.";
const CODEX_WAITING_INSTRUCTIONS = "Send a message in a local Codex task and wait for the reply. Still waiting? Check Settings → Hooks.";
const STORAGE_BLOCKED = "Breather can’t read your saved settings. Check local file access, then restart Breather.";
const REMOVE_HOOKS_FAILED = "Monitoring is paused. Breather couldn’t remove its hooks. Click Retry disconnect.";
const FEEDBACK_URL = "https://github.com/zly1203/Breather/issues";
const CONNECTION_COPY = "Breather never saves your chats.";
let onboardingComplete = false;
let supportVisible = false;
let launchAtLoginEnabled = null;
let diagnosticsPreview = null;
let diagnosticsPreviewTimer = null;
let destructiveResetTimer = null;
let refreshPromise = null;
let refreshRequested = false;
let supportRefreshRevision = 0;
let feedbackRevision = 0;
// This only controls the guide. Connecting never queues a monitoring request.
let connectionGuideVisible = false;
let startInProgress = false;
let projectOpenInProgress = false;

try {
  onboardingComplete = localStorage.getItem("breather-codex-onboarding-v1") === "complete";
} catch {}

function isMonitoringConfigured() {
  return latestMonitoringState?.configured === true;
}

function formatMinutes(min) {
  if (min < 1) return "<1m";
  if (min < 60) return `${min}m`;
  const h = Math.floor(min / 60);
  const m = min % 60;
  return m > 0 ? `${h}h ${m}m` : `${h}h`;
}

function updateBlob(stats) {
  // The desktop frontend and backend ship together; the backend is the single
  // source of truth for fatigue. Connection/storage issues temporarily take
  // visual precedence without changing the underlying session or score.
  latestCharacter = stats && STATE_MAP[stats.character] ? stats.character : "idle";
  renderBlob();
}

function hasStorageIssue() {
  return ["write_pending", "protected"].includes(latestMonitoringState?.history);
}

function setupBlockedByStorage(status) {
  return status?.setup === "error" && status.history === "protected";
}

function renderBlob() {
  const needsAttention = hasStorageIssue() ||
    ["error", "disconnect_error", "codex_not_found"].includes(latestMonitoringState?.setup);
  const stateKey = needsAttention
    ? "attention"
    : latestMonitoringState?.setup === "review_required" ? "calm" : STATE_MAP[latestCharacter].blob;

  if (stateKey !== currentBlobState) {
    clearTimeout(blobTransitionTimer);
    blobContainer.style.opacity = "0";
    blobTransitionTimer = setTimeout(() => {
      blobContainer.innerHTML = window.createBlobSVG(stateKey);
      blobContainer.style.opacity = "1";
    }, 300);
    currentBlobState = stateKey;
  }
}

function updateMonitoringStatus(status) {
  latestMonitoringState = status;
  if (status?.configured || status?.setup !== "review_required" || hasStorageIssue()) {
    connectionGuideVisible = false;
  }
  // A general history error does not mean the user's pause was lost. Only
  // retain this warning after an observed failed Pause in this UI.
  if (status?.enabled || status?.history === "ready") {
    pauseNeedsPersistence = false;
    if ([PAUSE_RESTART_WARNING, DISCONNECT_SAVE_FAILED].includes(supportFeedback.textContent)) {
      setSupportFeedback(status.enabled ? "Monitoring resumed." : "Breather will stay paused when reopened.", "ok");
    }
  }
  renderBlob();

  if (!status) {
    setMonitoringMessage("Checking connection…", "checking");
    updateStartControl();
    return;
  }

  // Only the backend can confirm an explicit Start. The UI hint controls
  // window presentation, never permission to begin monitoring.
  if (status.configured) {
    onboardingComplete = true;
    try {
      localStorage.setItem("breather-codex-onboarding-v1", "complete");
    } catch {}
  }

  if (status.setup === "ready") {
    if (!status.configured) {
      setMonitoringMessage("Ready to start", "checking");
    } else if (pauseNeedsPersistence) {
      setMonitoringMessage("Paused · Keep Breather open", "attention");
    } else if (hasStorageIssue()) {
      setMonitoringMessage(
        `${status.enabled ? "Monitoring" : "Paused"} · Check Help`,
        "error",
      );
    } else if (status.enabled) {
      setMonitoringMessage("Monitoring", "ok");
    } else {
      setMonitoringMessage("Paused", "attention");
    }
  } else if (status.setup === "disconnected") {
    setMonitoringMessage("Codex connection · Paused", "attention");
  } else if (status.setup === "disconnect_error") {
    setMonitoringMessage("Codex disconnect needs attention", "error");
  } else if (status.setup === "review_required") {
    setMonitoringMessage(status.configured ? "Waiting for Codex" : connectionGuideVisible ? "Connect Codex" : "Not started", "checking");
  } else if (status.setup === "codex_not_found") {
    setMonitoringMessage(
      status.configured ? "Codex connection needs attention" : "Open Codex to connect",
      "attention",
    );
  } else if (status.setup === "error") {
    setMonitoringMessage("Setup needs attention", "error");
  } else {
    setMonitoringMessage("Connecting to Codex…", "checking");
  }

  updateStartControl();
  if (supportVisible) renderSupportStatus(status);
}

function setMonitoringMessage(text, tone) {
  // Avoid retriggering the aria-live region on the 10-second refresh when
  // nothing visible has changed.
  if (monitoringStatus.textContent !== text) monitoringStatus.textContent = text;
  if (monitoringStatus.dataset.tone !== tone) monitoringStatus.dataset.tone = tone;
}

function updateIntensitySaveStatus(text = "", tone = "neutral") {
  clearTimeout(intensityFeedbackTimer);
  if (intensitySaveStatus.textContent !== text) intensitySaveStatus.textContent = text;
  if (intensitySaveStatus.dataset.tone !== tone) intensitySaveStatus.dataset.tone = tone;
  // Acknowledge an adjustment briefly, not as a permanent second status.
  // A later adjustment/error cancels this timer; refreshes never recreate it.
  if (tone === "saved") {
    intensityFeedbackTimer = setTimeout(() => updateIntensitySaveStatus(), 1800);
  }
}

function updateStartControl() {
  const setup = latestMonitoringState?.setup;
  const configured = isMonitoringConfigured();
  activityCard.hidden = connectionGuideVisible;
  intensityGroup.hidden = connectionGuideVisible;
  connectionCard.hidden = !connectionGuideVisible;
  openCodexProjectButton.disabled = startInProgress || projectOpenInProgress;
  openSupportButton.disabled = startInProgress || projectOpenInProgress;
  // Separate buttons keep a Connect click from becoming a Start if a signal
  // arrives between pressing and releasing the mouse or keyboard.
  const needsConnection = !configured && setup === "review_required";
  connectCodexButton.hidden = !needsConnection;
  connectCodexButton.disabled = !needsConnection || connectionGuideVisible ||
    startInProgress || projectOpenInProgress || !intensityLoaded || hasStorageIssue();
  if (needsConnection) {
    connectCodexButton.textContent = projectOpenInProgress ? "Opening Codex…"
      : connectionGuideVisible ? "Waiting for Codex" : "Connect Codex";
    startMonitoringButton.hidden = true;
    startMonitoringButton.disabled = true;
    footerLine.hidden = true;
    return;
  }
  if (startInProgress || projectOpenInProgress) {
    startMonitoringButton.hidden = false;
    startMonitoringButton.disabled = true;
    startMonitoringButton.textContent = startInProgress ? "Starting…" : "Opening Codex…";
    footerLine.hidden = true;
    return;
  }
  const setupNeedsRetry =
    setup === "codex_not_found" ||
    setup === "error" ||
    setup === "disconnected" ||
    setup === "disconnect_error";
  const showAction = !configured || setupNeedsRetry || setup === "review_required" || latestMonitoringState?.enabled === false;
  startMonitoringButton.hidden = !showAction;
  footerLine.hidden = showAction;

  if (!showAction) return;

  if (setupBlockedByStorage(latestMonitoringState)) {
    startMonitoringButton.disabled = false;
    startMonitoringButton.textContent = "Check local storage in Help";
  } else if (setup === "ready" && intensityLoaded) {
    startMonitoringButton.disabled = false;
    startMonitoringButton.textContent = configured ? "Resume monitoring" : "Start monitoring";
  } else if (setup === "ready") {
    startMonitoringButton.disabled = true;
    startMonitoringButton.textContent = "Loading settings…";
  } else if (setup === "disconnected") {
    startMonitoringButton.disabled = false;
    startMonitoringButton.textContent = "Reconnect Codex";
  } else if (setup === "disconnect_error") {
    startMonitoringButton.disabled = false;
    startMonitoringButton.textContent = "Retry disconnect";
  } else if (setup === "review_required") {
    startMonitoringButton.disabled = true;
    startMonitoringButton.textContent = "Waiting for Codex";
  } else if (setup === "codex_not_found" || setup === "error") {
    startMonitoringButton.disabled = false;
    startMonitoringButton.textContent = "Retry setup";
  } else {
    startMonitoringButton.disabled = true;
    startMonitoringButton.textContent = "Connecting…";
  }
}

function refresh() {
  refreshRequested = true;
  if (!refreshPromise) refreshPromise = refreshUntilCurrent();
  return refreshPromise;
}

function renderSession(stats) {
  // Desktop reports an ended session explicitly. Missing or partial readings
  // are not a reset: keep the last complete stats and illustration together.
  const empty = stats === null || (stats?.active === false && stats.character === "idle");
  if (!empty && (
    !Number.isSafeInteger(stats?.duration_minutes) || stats.duration_minutes < 0 ||
    !Number.isSafeInteger(stats.interaction_count) || stats.interaction_count < 0 ||
    !Object.prototype.hasOwnProperty.call(STATE_MAP, stats.character)
  )) return;

  updateBlob(empty ? null : stats);
  sessionValueEl.textContent = empty ? "—" : formatMinutes(stats.duration_minutes);
  interactionsValueEl.textContent = empty ? "—" : stats.interaction_count;
}

async function refreshUntilCurrent() {
  try {
    while (refreshRequested) {
      refreshRequested = false;
      const [session, today, monitoring] = await Promise.allSettled([
        invoke("get_session_stats"),
        invoke("get_today_total"),
        invoke("get_monitoring_status"),
      ]);

      // Events or user actions arriving during a read request a fresh pass.
      // Do not briefly paint the older state after, for example, Pause.
      if (refreshRequested) continue;

      if (session.status === "fulfilled") renderSession(session.value);
      if (today.status === "fulfilled" && Number.isFinite(today.value)) {
        todayValueEl.textContent = today.value > 0 ? formatMinutes(today.value) : "—";
      }
      if (monitoring.status === "fulfilled" && monitoring.value) {
        updateMonitoringStatus(monitoring.value);
      }
    }
  } finally {
    refreshPromise = null;
  }
}

async function loadIntensity() {
  try {
    const level = await invoke("get_intensity");
    slider.value = level;
    slider.disabled = false;
    lastSavedIntensity = level;
    intensityLoaded = true;
    updateIntensitySaveStatus();
    updateStartControl();
  } catch {
    updateIntensitySaveStatus("Unavailable", "error");
  }
}

let intensitySaveTimer = null;
let intensitySaveRevision = 0;
let lastSavedIntensity = null;
let intensityLoaded = false;
let intensitySaveChain = Promise.resolve();

function scheduleIntensitySave(delay = 180) {
  if (!isMonitoringConfigured()) {
    updateIntensitySaveStatus();
    return;
  }

  const level = parseInt(slider.value);
  const revision = ++intensitySaveRevision;
  updateIntensitySaveStatus("Updating…", "saving");
  clearTimeout(intensitySaveTimer);
  intensitySaveTimer = setTimeout(() => {
    intensitySaveChain = intensitySaveChain.then(async () => {
      if (level === lastSavedIntensity) {
        if (revision === intensitySaveRevision) {
          updateIntensitySaveStatus();
        }
        return;
      }
      try {
        await invoke("set_intensity", { level });
        lastSavedIntensity = level;
        if (revision === intensitySaveRevision) {
          updateIntensitySaveStatus("Updated", "saved");
          refresh();
        }
      } catch {
        if (revision === intensitySaveRevision) {
          slider.value = lastSavedIntensity;
          updateIntensitySaveStatus("Previous level kept", "error");
        }
      }
    });
  }, delay);
}

function setSupportFeedback(text, tone = "neutral") {
  if (supportFeedback.textContent !== text) supportFeedback.textContent = text;
  supportFeedback.dataset.tone = tone;
}

function formatSignalTime(timestampMs) {
  if (!Number.isFinite(timestampMs)) return "Not received yet";
  const elapsed = Math.max(0, Date.now() - timestampMs);
  if (elapsed < 60_000) return "Just now";
  if (elapsed < 60 * 60_000) return `${Math.floor(elapsed / 60_000)}m ago`;
  if (elapsed < 24 * 60 * 60_000) return `${Math.floor(elapsed / (60 * 60_000))}h ago`;
  return new Date(timestampMs).toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
  });
}

function historyStatusLabel(status) {
  if (status === "write_pending") return "Retrying save";
  if (status === "protected") return "Needs attention";
  return "Saving normally";
}

function setupRecoveryCommand(setup) {
  return setup === "disconnected" ? "reconnect_codex" : "retry_monitoring_setup";
}

function codexConnectionInstructions() {
  return isMonitoringConfigured() ? CODEX_WAITING_INSTRUCTIONS : CODEX_REVIEW_INSTRUCTIONS;
}

function renderSupportStatus(status) {
  if (status) {
    supportVersion.textContent = status.app_version ? `v${status.app_version}` : "Breather";
    supportMonitoring.textContent = !status.configured
      ? "Not started"
      : status.enabled
        ? status.setup === "ready" ? "Monitoring" : status.setup === "review_required" ? "Waiting for Codex" : "Needs attention"
        : "Paused";
    const codexLabels = {
      checking: "Checking",
      ready: "Connected",
      disconnected: "Disconnected",
      disconnect_error: "Removal failed",
      codex_not_found: "Not found",
      review_required: "Waiting for Codex",
      error: "Needs attention",
    };
    supportCodex.textContent = codexLabels[status.setup] || "Checking";
    supportLastSignal.textContent = formatSignalTime(status.last_signal_at);
    supportHistory.textContent = historyStatusLabel(status.history);
    toggleMonitoringButton.textContent = !status.configured ? "Not started"
      : status.enabled ? "Pause monitoring" : "Resume monitoring";
    // A running monitor must always remain pausable, even while Codex setup
    // is being checked or needs repair. Only Resume depends on a ready hook.
    toggleMonitoringButton.disabled =
      !status.configured || (!status.enabled && status.setup !== "ready");
    repairSetupButton.textContent = projectOpenInProgress
      ? "Opening Codex…"
      : status.setup === "review_required"
        ? "Open Codex project"
        : status.setup === "disconnected"
        ? "Reconnect Codex"
        : status.setup === "disconnect_error"
          ? "Retry disconnect"
          : "Repair setup";
    const blocked = setupBlockedByStorage(status);
    repairSetupButton.disabled = blocked || status.setup === "checking" || projectOpenInProgress;
    disconnectCodexButton.disabled =
      blocked ||
      status.setup === "checking" ||
      status.setup === "disconnect_error" ||
      status.setup === "disconnected" ||
      status.setup === "codex_not_found";
    if ((!blocked && supportFeedback.textContent === STORAGE_BLOCKED) ||
        (status.setup !== "disconnect_error" && supportFeedback.textContent === REMOVE_HOOKS_FAILED)) {
      setSupportFeedback("");
    }
    if (blocked && !supportFeedback.textContent) {
      setSupportFeedback(STORAGE_BLOCKED, "error");
    } else if (status.setup === "disconnect_error" && !supportFeedback.textContent) {
      setSupportFeedback(REMOVE_HOOKS_FAILED, "error");
    } else if (status.setup === "review_required" && !supportFeedback.textContent) {
      setSupportFeedback(codexConnectionInstructions());
    } else if (status.setup !== "review_required" &&
      [CODEX_REVIEW_INSTRUCTIONS, CODEX_WAITING_INSTRUCTIONS, CODEX_PROJECT_OPENED].includes(supportFeedback.textContent)) {
      const connected = status.configured ? "Codex connected." : "Codex connected. Go back and click Start monitoring.";
      setSupportFeedback(status.setup === "ready" ? connected : "", status.setup === "ready" ? "ok" : "neutral");
    }
  }
}

async function refreshSupport() {
  if (!supportVisible) return;
  const revision = ++supportRefreshRevision;
  renderSupportStatus(latestMonitoringState);
  await refresh();

  try {
    const enabled = await invoke("get_launch_at_login");
    if (revision !== supportRefreshRevision || !supportVisible) return;
    launchAtLoginEnabled = enabled;
    toggleLaunchAtLoginButton.textContent = launchAtLoginEnabled
      ? "Stop starting at login"
      : "Start at login";
    toggleLaunchAtLoginButton.disabled = false;
  } catch {
    if (revision !== supportRefreshRevision || !supportVisible) return;
    launchAtLoginEnabled = null;
    toggleLaunchAtLoginButton.textContent = "Login setting unavailable";
    toggleLaunchAtLoginButton.disabled = true;
  }
}

function showSupport(show) {
  if (startInProgress || projectOpenInProgress) return;
  if (show && connectionGuideVisible) closeConnectionGuide();
  supportVisible = show;
  dashboardView.hidden = show;
  supportView.hidden = !show;
  feedbackView.hidden = true;
  feedbackRevision += 1;
  openSupportButton.hidden = show;
  if (show) {
    setSupportFeedback(pauseNeedsPersistence ? PAUSE_RESTART_WARNING : "", pauseNeedsPersistence ? "error" : "neutral");
    refreshSupport();
    closeSupportButton.focus();
  } else {
    supportRefreshRevision += 1;
    resetDestructiveButtons();
    clearTimeout(diagnosticsPreviewTimer);
    diagnosticsPreview = null;
    exportDiagnosticsButton.textContent = "Export diagnostics";
    openSupportButton.focus();
  }
}

async function runSupportAction(
  button,
  pendingText,
  action,
  successText,
  failureText = "That change could not be completed safely.",
) {
  button.disabled = true;
  setSupportFeedback(pendingText);
  try {
    await action();
    await refresh();
    setSupportFeedback(typeof successText === "function" ? successText() : successText, "ok");
    return true;
  } catch {
    // Re-read state before describing a fail-closed action. A disk error may
    // prevent persistence while Pause still succeeds for the current run.
    await refresh();
    const message = typeof failureText === "function" ? failureText() : failureText;
    setSupportFeedback(message, "error");
    return false;
  } finally {
    button.disabled = false;
    await refreshSupport();
  }
}

function resetDestructiveButtons() {
  clearTimeout(destructiveResetTimer);
  destructiveResetTimer = null;
  clearHistoryButton.dataset.confirming = "false";
  clearHistoryButton.textContent = "Delete local history";
  disconnectCodexButton.dataset.confirming = "false";
  disconnectCodexButton.textContent = "Disconnect Codex";
}

function armDestructiveButton(button, confirmationText) {
  const alreadyConfirming = button.dataset.confirming === "true";
  if (alreadyConfirming) return true;
  resetDestructiveButtons();
  button.dataset.confirming = "true";
  button.textContent = confirmationText;
  destructiveResetTimer = setTimeout(resetDestructiveButtons, 6000);
  return false;
}

openSupportButton.addEventListener("click", () => showSupport(true));
closeSupportButton.addEventListener("click", () => showSupport(false));

async function readSafeDiagnostics() {
  const preview = await invoke("get_diagnostics_snapshot");
  const privacy = preview?.privacy || {};
  const isSafe =
    privacy.contains_prompt_content === false &&
    privacy.contains_file_or_project_paths === false &&
    privacy.contains_claude_session_identifiers === false &&
    privacy.contains_codex_session_identifiers === false &&
    privacy.contains_raw_application_logs === false &&
    privacy.uploaded_automatically === false;
  if (!isSafe) throw new Error("unsafe diagnostic contract");
  return preview;
}

// Never copy a raw snapshot, even after the export privacy check: the full
// report includes timestamps and events from earlier builds.
function makeFeedbackSummary(snapshot) {
  const { app_version: version, architecture } = snapshot.application;
  const unclean = snapshot.current_run.previous_run_unclean_detected;
  if (typeof version !== "string" || version.length > 32 ||
      !/^\d+\.\d+\.\d+(?:\+(?:gh\d+\.\d+|local\d+|preview))?$/.test(version) ||
      !["aarch64", "x86_64"].includes(architecture) ||
      typeof unclean !== "boolean" || !Array.isArray(snapshot.events)) {
    throw new Error("unsupported diagnostics");
  }
  const codes = new Set();
  if (unclean) codes.add("previous_run_did_not_exit_cleanly");
  const allowed = ["process_panicked", "state_persistence_unavailable",
    "hook_setup_failed", "notification_submission_failed"];
  for (const event of snapshot.events) {
    if (event?.app_version === version && allowed.includes(event.error_code)) {
      codes.add(event.error_code);
    }
  }
  return [`Breather ${version} · ${architecture}`, ...codes].join("\n");
}

openFeedbackButton.addEventListener("click", async () => {
  const revision = ++feedbackRevision;
  resetDestructiveButtons();
  supportView.hidden = true;
  feedbackView.hidden = false;
  feedbackSummary.textContent = "Preparing summary…";
  feedbackNote.textContent = "Nothing is sent automatically.";
  copyStatus.textContent = "";
  copySummaryButton.disabled = true;
  closeFeedbackButton.focus();
  try {
    const snapshot = await readSafeDiagnostics();
    if (revision !== feedbackRevision) return;
    feedbackSummary.textContent = makeFeedbackSummary(snapshot);
    if (snapshot.current_run.previous_run_unclean_detected) {
      feedbackNote.textContent = "Breather didn’t close normally last time. Nothing was sent.";
    }
    copySummaryButton.disabled = false;
  } catch {
    if (revision === feedbackRevision) feedbackSummary.textContent = "Summary unavailable. You can still report a problem.";
  }
});

function closeFeedback() {
  feedbackRevision += 1;
  feedbackView.hidden = true;
  supportView.hidden = false;
  feedbackSummary.textContent = "";
  feedbackNote.textContent = "";
  copyStatus.textContent = "";
  copySummaryButton.disabled = true;
  openFeedbackButton.focus();
}
closeFeedbackButton.addEventListener("click", closeFeedback);

openFeedbackPageButton.addEventListener("click", async () => {
  if (feedbackView.hidden || openFeedbackPageButton.disabled) return;
  const revision = feedbackRevision;
  openFeedbackPageButton.disabled = true;
  try {
    const opened = await invoke("open_feedback_page").catch(() => false);
    if (revision === feedbackRevision) copyStatus.textContent = opened ? "Paste only what you want to share." : FEEDBACK_URL;
  } finally {
    openFeedbackPageButton.disabled = false;
  }
});

copySummaryButton.addEventListener("click", async () => {
  if (copySummaryButton.disabled || feedbackView.hidden) return;
  const revision = feedbackRevision;
  try {
    await window.navigator.clipboard.writeText(feedbackSummary.textContent);
    if (revision === feedbackRevision) copyStatus.textContent = "Summary copied. Nothing was sent.";
  } catch {
    if (revision === feedbackRevision) copyStatus.textContent = "Select and copy the summary above.";
  }
});

toggleMonitoringButton.addEventListener("click", async () => {
  const enabled = !!latestMonitoringState?.enabled;
  if (!isMonitoringConfigured() || (!enabled && latestMonitoringState?.setup !== "ready")) return;
  await runSupportAction(
    toggleMonitoringButton,
    enabled ? "Pausing…" : "Resuming…",
    () => invoke(enabled ? "disable_monitoring" : "enable_monitoring"),
    enabled ? "Monitoring paused." : "Monitoring resumed.",
    () => {
      if (enabled && latestMonitoringState?.enabled === false) {
        pauseNeedsPersistence = hasStorageIssue();
        updateMonitoringStatus(latestMonitoringState);
        return pauseNeedsPersistence ? PAUSE_RESTART_WARNING : "Monitoring paused.";
      }
      return "That change could not be completed safely.";
    },
  );
});

toggleLaunchAtLoginButton.addEventListener("click", async () => {
  if (launchAtLoginEnabled === null) return;
  const next = !launchAtLoginEnabled;
  const succeeded = await runSupportAction(
    toggleLaunchAtLoginButton,
    "Updating login setting…",
    () => invoke("set_launch_at_login", { enabled: next }),
    next ? "Breather will start at login." : "Breather will not start at login.",
  );
  if (succeeded) launchAtLoginEnabled = next;
});

testNotificationButton.addEventListener("click", async () => {
  const succeeded = await runSupportAction(
    testNotificationButton,
    "Sending test…",
    () => invoke("test_notification"),
    "Sent to macOS. No banner? Check Focus and Notifications → Breather.",
    "Couldn’t send a test. Check System Settings → Notifications → Breather.",
  );
  testNotificationButton.textContent = succeeded ? "Send another test" : "Test notification";
});

repairSetupButton.addEventListener("click", () => {
  if (projectOpenInProgress) return;
  const setup = latestMonitoringState?.setup;
  if (setup === "review_required") return openCodexProject();
  const reconnecting = setup === "disconnected";
  const retryingDisconnect = setup === "disconnect_error";
  return runSupportAction(
    repairSetupButton,
    reconnecting
      ? "Reconnecting Codex…"
      : retryingDisconnect
        ? "Retrying disconnect…"
        : "Checking Codex setup…",
    () => invoke(setupRecoveryCommand(setup)),
    () => latestMonitoringState?.setup === "review_required"
      ? codexConnectionInstructions()
      : reconnecting
        ? "Codex reconnected. Monitoring is still paused."
        : retryingDisconnect
          ? "Codex disconnected. Monitoring remains paused."
          : "Codex setup is ready.",
    retryingDisconnect ? REMOVE_HOOKS_FAILED : undefined,
  );
});

exportDiagnosticsButton.addEventListener("click", async () => {
  if (!diagnosticsPreview) {
    exportDiagnosticsButton.disabled = true;
    setSupportFeedback("Preparing a privacy-safe preview…");
    try {
      const preview = await readSafeDiagnostics();
      diagnosticsPreview = preview;
      exportDiagnosticsButton.textContent = "Choose save location";
      setSupportFeedback(
        `Preview: ${preview.event_count} technical events; no work content or paths. Click again to save.`,
        "ok",
      );
      clearTimeout(diagnosticsPreviewTimer);
      diagnosticsPreviewTimer = setTimeout(() => {
        diagnosticsPreview = null;
        exportDiagnosticsButton.textContent = "Export diagnostics";
      }, 15000);
    } catch {
      setSupportFeedback("Diagnostics are unavailable for this run.", "error");
    } finally {
      exportDiagnosticsButton.disabled = false;
    }
    return;
  }

  exportDiagnosticsButton.disabled = true;
  setSupportFeedback("Waiting for a save location…");
  try {
    const destinationPath = await invoke("choose_diagnostics_destination");
    if (!destinationPath) {
      setSupportFeedback("Export cancelled. Nothing was written.");
      return;
    }
    await invoke("export_diagnostics", { destinationPath });
    diagnosticsPreview = null;
    exportDiagnosticsButton.textContent = "Export diagnostics";
    setSupportFeedback("Diagnostics saved. Review the file before sharing it.", "ok");
  } catch {
    setSupportFeedback("Diagnostics could not be saved at that location.", "error");
  } finally {
    exportDiagnosticsButton.disabled = false;
  }
});

disconnectCodexButton.addEventListener("click", async () => {
  if (!armDestructiveButton(disconnectCodexButton, "Click again to disconnect")) {
    setSupportFeedback("History is preserved. Only Breather’s Codex hooks will be removed.");
    return;
  }
  resetDestructiveButtons();
  const wasEnabled = latestMonitoringState?.enabled;
  await runSupportAction(
    disconnectCodexButton,
    "Disconnecting Codex…",
    () => invoke("disconnect_codex"),
    "Codex disconnected. Your history was preserved.",
    () => {
      if (latestMonitoringState?.setup === "disconnect_error") return REMOVE_HOOKS_FAILED;
      if (latestMonitoringState?.enabled === false && hasStorageIssue()) {
        if (!wasEnabled) return "Couldn’t save the disconnect. Monitoring is still off.";
        pauseNeedsPersistence = true;
        updateMonitoringStatus(latestMonitoringState);
        return DISCONNECT_SAVE_FAILED;
      }
      return "Codex could not be disconnected safely.";
    },
  );
});

clearHistoryButton.addEventListener("click", async () => {
  if (!armDestructiveButton(clearHistoryButton, "Click again to permanently delete")) {
    setSupportFeedback("This deletes Breather activity only. Codex settings are unchanged.");
    return;
  }
  resetDestructiveButtons();
  await runSupportAction(
    clearHistoryButton,
    "Deleting local history…",
    () => invoke("clear_activity"),
    "Local Breather history deleted.",
  );
});

document.addEventListener("keydown", (event) => {
  if (event.key !== "Escape") return;
  if (supportVisible && !feedbackView.hidden) closeFeedback();
  else if (supportVisible) showSupport(false);
  else if (connectionGuideVisible) closeConnectionGuide();
});

slider.addEventListener("input", () => scheduleIntensitySave());
slider.addEventListener("change", () => scheduleIntensitySave(0));

function closeConnectionGuide() {
  connectionGuideVisible = false;
  updateMonitoringStatus(latestMonitoringState);
  connectCodexButton.focus();
}

cancelConnectionButton.addEventListener("click", closeConnectionGuide);

openCodexProjectButton.addEventListener("click", () => {
  if (connectionGuideVisible) return openCodexProject();
});

async function openCodexProject() {
  if (startInProgress || projectOpenInProgress) return;
  const fromSupport = supportVisible;
  projectOpenInProgress = true;
  updateStartControl();
  if (fromSupport) renderSupportStatus(latestMonitoringState);
  try {
    // The native picker opens only the project the user chooses. It does not
    // edit Codex's private state, approve hooks, or send a model request.
    const opened = await invoke("open_codex_project");
    if (fromSupport && latestMonitoringState?.setup === "review_required") {
      setSupportFeedback(opened
        ? CODEX_PROJECT_OPENED
        : "No folder selected. Monitoring is unchanged.");
    } else if (connectionGuideVisible) {
      if (!opened) closeConnectionGuide();
      else connectionCopy.textContent = "Project opened. Reload Hooks in Codex.";
    }
  } catch {
    if (fromSupport && latestMonitoringState?.setup === "review_required") {
      setSupportFeedback("Couldn’t open Codex. Open a local project there, then check Hooks.", "error");
    } else if (connectionGuideVisible) {
      closeConnectionGuide();
      updateIntensitySaveStatus("Couldn’t open Codex", "error");
    }
  } finally {
    projectOpenInProgress = false;
    updateStartControl();
    if (fromSupport) renderSupportStatus(latestMonitoringState);
  }
}

connectCodexButton.addEventListener("click", () => {
  if (connectCodexButton.disabled || connectCodexButton.hidden || supportVisible) return;
  connectionCopy.textContent = CONNECTION_COPY;
  connectionGuideVisible = true;
  updateMonitoringStatus(latestMonitoringState);
  cancelConnectionButton.focus();
});

startMonitoringButton.addEventListener("click", async () => {
  if (startMonitoringButton.disabled || startMonitoringButton.hidden || supportVisible) return;
  if (setupBlockedByStorage(latestMonitoringState)) return showSupport(true);
  const setup = latestMonitoringState?.setup;
  if (setup !== "ready") {
    if (!setup || setup === "checking" || setup === "review_required") return;

    startMonitoringButton.disabled = true;
    startMonitoringButton.textContent = "Checking…";
    try {
      await invoke(setupRecoveryCommand(setup));
    } catch {}
    await refresh();
    return;
  }
  if (hasStorageIssue()) {
    updateIntensitySaveStatus("Check local storage in Help", "error");
    return;
  }
  startInProgress = true;
  updateStartControl();
  const level = parseInt(slider.value);

  try {
    await invoke("set_intensity", { level });
    // Recheck after saving: a disconnect or storage failure must not turn a
    // previously requested Start into a later, unexpected activation.
    if (latestMonitoringState?.setup !== "ready" || hasStorageIssue()) return;
    await invoke("enable_monitoring");
    lastSavedIntensity = level;
    updateIntensitySaveStatus();
    latestMonitoringState = { ...latestMonitoringState, configured: true, enabled: true };
    updateMonitoringStatus(latestMonitoringState);
    refresh();
  } catch {
    updateIntensitySaveStatus("Couldn’t start", "error");
  } finally {
    startInProgress = false;
    updateStartControl();
  }
});

listen("session-updated", () => {
  refresh();
});

listen("monitoring-status-updated", () => {
  refresh();
});

// Initial render.
updateBlob(null);
updateStartControl();
if (!onboardingComplete) {
  invoke("show_onboarding_window").catch(() => {});
}
loadIntensity();
refresh();
setInterval(refresh, 10000);
