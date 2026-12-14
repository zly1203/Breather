const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const slider = document.getElementById("intensity-slider");
const blobContainer = document.getElementById("blob-container");
const monitoringStatus = document.getElementById("monitoring-status");
const intensitySaveStatus = document.getElementById("intensity-save-status");
const startMonitoringButton = document.getElementById("start-monitoring");
const footerLine = document.getElementById("footer-line");
const dashboardView = document.getElementById("dashboard-view");
const supportView = document.getElementById("support-view");
const openSupportButton = document.getElementById("open-support");
const closeSupportButton = document.getElementById("close-support");
const supportVersion = document.getElementById("support-version");
const supportMonitoring = document.getElementById("support-monitoring");
const supportClaude = document.getElementById("support-claude");
const supportLastSignal = document.getElementById("support-last-signal");
const supportHistory = document.getElementById("support-history");
const supportFeedback = document.getElementById("support-feedback");
const toggleMonitoringButton = document.getElementById("toggle-monitoring");
const toggleLaunchAtLoginButton = document.getElementById("toggle-launch-at-login");
const testNotificationButton = document.getElementById("test-notification");
const repairSetupButton = document.getElementById("repair-setup");
const exportDiagnosticsButton = document.getElementById("export-diagnostics");
const disconnectClaudeButton = document.getElementById("disconnect-claude");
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
let onboardingComplete = false;
let enableMonitoringPromise = null;
let supportVisible = false;
let launchAtLoginEnabled = null;
let diagnosticsPreview = null;
let diagnosticsPreviewTimer = null;
let destructiveResetTimer = null;
let refreshPromise = null;
let refreshRequested = false;
let supportRefreshRevision = 0;

try {
  onboardingComplete = localStorage.getItem("breather-onboarding-v1") === "complete";
} catch {}

function isMonitoringConfigured() {
  return latestMonitoringState?.configured ?? onboardingComplete;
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

function renderBlob() {
  const needsAttention = hasStorageIssue() ||
    ["error", "disconnect_error", "claude_not_found"].includes(latestMonitoringState?.setup);
  const stateKey = needsAttention ? "attention" : STATE_MAP[latestCharacter].blob;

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
  // A general history error does not mean the user's pause was lost. Only
  // retain this warning after an observed failed Pause in this UI.
  if (status?.enabled || status?.history === "ready") {
    pauseNeedsPersistence = false;
    if (supportFeedback.textContent === PAUSE_RESTART_WARNING) {
      setSupportFeedback(status.enabled ? "Monitoring resumed." : "Breather will stay paused when reopened.", "ok");
    }
  }
  renderBlob();

  if (!status) {
    setMonitoringMessage("Checking connection…", "checking");
    updateStartControl();
    return;
  }

  // Backend state is the durable source of truth. localStorage remains only
  // as a one-release migration hint for the earlier Start implementation.
  if (status.configured) {
    onboardingComplete = true;
    try {
      localStorage.setItem("breather-onboarding-v1", "complete");
    } catch {}
  }

  if (status.setup === "ready") {
    if (!status.configured) {
      if (onboardingComplete) {
        setMonitoringMessage("Restoring monitoring…", "checking");
        resumeMonitoring();
      } else {
        setMonitoringMessage("Ready to monitor", "ok");
      }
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
    setMonitoringMessage("Claude connection · Paused", "attention");
  } else if (status.setup === "disconnect_error") {
    setMonitoringMessage("Claude disconnect needs attention", "error");
  } else if (status.setup === "claude_not_found") {
    setMonitoringMessage(
      status.configured ? "Claude connection needs attention" : "Open Claude Code to connect",
      "attention",
    );
  } else if (status.setup === "error") {
    setMonitoringMessage("Setup needs attention", "error");
  } else {
    setMonitoringMessage("Connecting to Claude…", "checking");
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
  const setupNeedsRetry =
    setup === "claude_not_found" ||
    setup === "error" ||
    setup === "disconnected" ||
    setup === "disconnect_error";
  const showAction = !configured || setupNeedsRetry || latestMonitoringState?.enabled === false;
  startMonitoringButton.hidden = !showAction;
  footerLine.hidden = showAction;

  if (!showAction) return;

  if (setup === "ready" && intensityLoaded) {
    startMonitoringButton.disabled = false;
    startMonitoringButton.textContent = configured ? "Resume monitoring" : "Start monitoring";
  } else if (setup === "ready") {
    startMonitoringButton.disabled = true;
    startMonitoringButton.textContent = "Loading settings…";
  } else if (setup === "disconnected") {
    startMonitoringButton.disabled = false;
    startMonitoringButton.textContent = "Reconnect Claude";
  } else if (setup === "disconnect_error") {
    startMonitoringButton.disabled = false;
    startMonitoringButton.textContent = "Retry disconnect";
  } else if (setup === "claude_not_found" || setup === "error") {
    startMonitoringButton.disabled = false;
    startMonitoringButton.textContent = "Retry setup";
  } else {
    startMonitoringButton.disabled = true;
    startMonitoringButton.textContent = "Connecting…";
  }
}

function resumeMonitoring() {
  if (enableMonitoringPromise || latestMonitoringState?.setup !== "ready") return;

  enableMonitoringPromise = invoke("enable_monitoring")
    .then(() => refresh())
    .catch(() => {
      setMonitoringMessage("Monitoring needs attention", "error");
    })
    .finally(() => {
      enableMonitoringPromise = null;
    });
}

function refresh() {
  refreshRequested = true;
  if (!refreshPromise) refreshPromise = refreshUntilCurrent();
  return refreshPromise;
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

      // A failed read is not an empty session or a lost connection. Keep each
      // last successful value, while a successful null still clears a session.
      if (
        session.status === "fulfilled" &&
        (session.value === null || Number.isFinite(session.value?.duration_minutes))
      ) {
        const stats = session.value;
        updateBlob(stats);
        sessionValueEl.textContent = stats ? formatMinutes(stats.duration_minutes) : "—";
        interactionsValueEl.textContent = stats ? stats.interaction_count : "—";
      }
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
  return setup === "disconnected" ? "reconnect_claude" : "retry_monitoring_setup";
}

function renderSupportStatus(status) {
  if (status) {
    supportVersion.textContent = `Breather ${status.app_version || ""}`.trim();
    supportMonitoring.textContent = !status.configured
      ? "Not started"
      : status.enabled
        ? status.setup === "ready" ? "Monitoring" : "Needs attention"
        : "Paused";
    const claudeLabels = {
      checking: "Checking",
      ready: "Connected",
      disconnected: "Disconnected",
      disconnect_error: "Disconnect needs attention",
      claude_not_found: "Not found",
      error: "Needs attention",
    };
    supportClaude.textContent = claudeLabels[status.setup] || "Checking";
    supportLastSignal.textContent = formatSignalTime(status.last_signal_at);
    supportHistory.textContent = historyStatusLabel(status.history);
    toggleMonitoringButton.textContent = status.enabled ? "Pause monitoring" : "Resume monitoring";
    // A running monitor must always remain pausable, even while Claude setup
    // is being checked or needs repair. Only Resume depends on a ready hook.
    toggleMonitoringButton.disabled =
      !status.configured || (!status.enabled && status.setup !== "ready");
    repairSetupButton.textContent =
      status.setup === "disconnected"
        ? "Reconnect Claude"
        : status.setup === "disconnect_error"
          ? "Retry disconnect"
          : "Repair setup";
    repairSetupButton.disabled = status.setup === "checking";
    disconnectClaudeButton.disabled =
      status.setup === "checking" ||
      status.setup === "disconnected" ||
      status.setup === "claude_not_found";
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
  supportVisible = show;
  dashboardView.hidden = show;
  supportView.hidden = !show;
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
    setSupportFeedback(successText, "ok");
    await refresh();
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
  disconnectClaudeButton.dataset.confirming = "false";
  disconnectClaudeButton.textContent = "Disconnect Claude";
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

toggleMonitoringButton.addEventListener("click", async () => {
  const enabled = !!latestMonitoringState?.enabled;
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
    "Test sent. If it is hidden, check macOS Notification settings.",
  );
  if (succeeded) testNotificationButton.textContent = "Send another test";
});

repairSetupButton.addEventListener("click", () => {
  const setup = latestMonitoringState?.setup;
  const reconnecting = setup === "disconnected";
  const retryingDisconnect = setup === "disconnect_error";
  return runSupportAction(
    repairSetupButton,
    reconnecting
      ? "Reconnecting Claude…"
      : retryingDisconnect
        ? "Retrying disconnect…"
        : "Checking Claude setup…",
    () => invoke(setupRecoveryCommand(setup)),
    reconnecting
      ? "Claude reconnected. Monitoring is still paused."
      : retryingDisconnect
        ? "Claude disconnected. Monitoring remains paused."
        : "Claude setup is ready.",
  );
});

exportDiagnosticsButton.addEventListener("click", async () => {
  if (!diagnosticsPreview) {
    exportDiagnosticsButton.disabled = true;
    setSupportFeedback("Preparing a privacy-safe preview…");
    try {
      const preview = await invoke("get_diagnostics_snapshot");
      const privacy = preview?.privacy || {};
      const isSafe =
        privacy.contains_prompt_content === false &&
        privacy.contains_file_or_project_paths === false &&
        privacy.contains_claude_session_identifiers === false &&
        privacy.contains_raw_application_logs === false &&
        privacy.uploaded_automatically === false;
      if (!isSafe) throw new Error("unsafe diagnostic contract");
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

disconnectClaudeButton.addEventListener("click", async () => {
  if (!armDestructiveButton(disconnectClaudeButton, "Click again to disconnect")) {
    setSupportFeedback("History is preserved. Only Breather’s Claude hooks will be removed.");
    return;
  }
  resetDestructiveButtons();
  await runSupportAction(
    disconnectClaudeButton,
    "Disconnecting Claude…",
    () => invoke("disconnect_claude"),
    "Claude disconnected. Your history was preserved.",
    () =>
      latestMonitoringState?.enabled === false
        ? "Claude stayed connected, but monitoring is paused for this run. The pause was not saved."
        : "Claude could not be disconnected safely.",
  );
});

clearHistoryButton.addEventListener("click", async () => {
  if (!armDestructiveButton(clearHistoryButton, "Click again to permanently delete")) {
    setSupportFeedback("This deletes Breather activity only. Claude settings are unchanged.");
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
  if (event.key === "Escape" && supportVisible) showSupport(false);
});

slider.addEventListener("input", () => scheduleIntensitySave());
slider.addEventListener("change", () => scheduleIntensitySave(0));

startMonitoringButton.addEventListener("click", async () => {
  const setup = latestMonitoringState?.setup;
  if (setup !== "ready") {
    if (setup === "checking") return;

    startMonitoringButton.disabled = true;
    startMonitoringButton.textContent = "Checking…";
    try {
      await invoke(setupRecoveryCommand(setup));
    } catch {}
    await refresh();
    return;
  }
  if (!intensityLoaded) return;

  startMonitoringButton.disabled = true;
  startMonitoringButton.textContent = "Starting…";
  const level = parseInt(slider.value);

  try {
    await invoke("set_intensity", { level });
    await invoke("enable_monitoring");
    lastSavedIntensity = level;
    onboardingComplete = true;
    try {
      localStorage.setItem("breather-onboarding-v1", "complete");
    } catch {}
    updateIntensitySaveStatus();
    latestMonitoringState = { ...latestMonitoringState, configured: true, enabled: true };
    updateMonitoringStatus(latestMonitoringState);
    refresh();
  } catch {
    updateIntensitySaveStatus("Couldn’t start", "error");
    startMonitoringButton.disabled = false;
    startMonitoringButton.textContent = "Try again";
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
