const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const slider = document.getElementById("intensity-slider");
const blobContainer = document.getElementById("blob-container");
const monitoringStatus = document.getElementById("monitoring-status");
const intensitySaveStatus = document.getElementById("intensity-save-status");
const startMonitoringButton = document.getElementById("start-monitoring");
const footerLine = document.getElementById("footer-line");

const sessionValueEl = document.getElementById("session-value");
const interactionsValueEl = document.getElementById("interactions-value");
const todayValueEl = document.getElementById("today-value");

const STATE_MAP = {
  idle:  { blob: "calm" },
  fresh: { blob: "fresh" },
  tired: { blob: "tired" },
};

let currentBlobState = null;
let latestMonitoringState = null;
let onboardingComplete = false;
let enableMonitoringPromise = null;

try {
  onboardingComplete = localStorage.getItem("breather-onboarding-v1") === "complete";
} catch {}

function formatMinutes(min) {
  if (min < 1) return "<1m";
  if (min < 60) return `${min}m`;
  const h = Math.floor(min / 60);
  const m = min % 60;
  return m > 0 ? `${h}h ${m}m` : `${h}h`;
}

function updateBlob(stats) {
  // The desktop frontend and backend ship together; the backend is the single
  // source of truth for the character. Unknown input safely falls back to idle.
  const stateKey = stats && STATE_MAP[stats.character] ? stats.character : "idle";

  if (stateKey !== currentBlobState) {
    blobContainer.style.opacity = "0";
    setTimeout(() => {
      blobContainer.innerHTML = window.createBlobSVG(STATE_MAP[stateKey].blob);
      blobContainer.style.opacity = "1";
    }, 300);
    currentBlobState = stateKey;
  }
}

function updateMonitoringStatus(status) {
  latestMonitoringState = status;

  if (!status) {
    setMonitoringMessage("Checking connection…", "checking");
    updateStartControl();
    return;
  }

  if (status.setup === "ready") {
    if (!onboardingComplete) {
      setMonitoringMessage("Ready to monitor", "ok");
    } else if (status.enabled) {
      setMonitoringMessage(
        status.tracking ? "Monitoring · Active" : "Monitoring · Waiting",
        "ok",
      );
    } else {
      setMonitoringMessage("Resuming monitoring…", "checking");
      resumeMonitoring();
    }
  } else if (status.setup === "claude_not_found") {
    setMonitoringMessage("Open Claude Code to connect", "attention");
  } else if (status.setup === "error") {
    setMonitoringMessage("Setup needs attention", "error");
  } else {
    setMonitoringMessage("Connecting to Claude…", "checking");
  }

  updateStartControl();
}

function setMonitoringMessage(text, tone) {
  // Avoid retriggering the aria-live region on the 10-second refresh when
  // nothing visible has changed.
  if (monitoringStatus.textContent !== text) monitoringStatus.textContent = text;
  if (monitoringStatus.dataset.tone !== tone) monitoringStatus.dataset.tone = tone;
}

function updateIntensitySaveStatus(text, tone = "neutral") {
  intensitySaveStatus.textContent = text;
  intensitySaveStatus.dataset.tone = tone;
}

function updateStartControl() {
  const setup = latestMonitoringState?.setup;
  const setupNeedsRetry = setup === "claude_not_found" || setup === "error";
  const showAction = !onboardingComplete || setupNeedsRetry;
  startMonitoringButton.hidden = !showAction;
  footerLine.hidden = showAction;

  if (!showAction) return;

  if (setup === "ready" && intensityLoaded) {
    startMonitoringButton.disabled = false;
    startMonitoringButton.textContent = "Start monitoring";
  } else if (setup === "ready") {
    startMonitoringButton.disabled = true;
    startMonitoringButton.textContent = "Loading settings…";
  } else if (setup === "claude_not_found") {
    startMonitoringButton.disabled = false;
    startMonitoringButton.textContent = "Retry setup";
  } else if (setup === "error") {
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

async function refresh() {
  let sessionStats = null;
  let todayTotal = 0;
  let monitorState = null;

  try {
    const stats = await invoke("get_session_stats");
    if (stats && stats.duration_minutes !== undefined) {
      sessionStats = stats;
    }
  } catch {}

  try {
    todayTotal = await invoke("get_today_total");
  } catch {}

  try {
    monitorState = await invoke("get_monitoring_status");
  } catch {}

  // Header state. Monitoring status is operational; the character shows mood.
  updateBlob(sessionStats);
  updateMonitoringStatus(monitorState);

  // Activity card: always 3 rows, "—" as placeholder for missing values.
  const sessionMin = sessionStats ? sessionStats.duration_minutes : 0;
  const hasSession = !!sessionStats;

  todayValueEl.textContent = todayTotal > 0 ? formatMinutes(todayTotal) : "—";

  sessionValueEl.textContent = hasSession ? formatMinutes(sessionMin) : "—";

  interactionsValueEl.textContent = hasSession ? sessionStats.interaction_count : "—";

}

async function loadIntensity() {
  try {
    const level = await invoke("get_intensity");
    slider.value = level;
    slider.disabled = false;
    lastSavedIntensity = level;
    intensityLoaded = true;
    updateIntensitySaveStatus(onboardingComplete ? "Active now" : "Choose a level");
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
  if (!onboardingComplete) {
    updateIntensitySaveStatus("Ready");
    return;
  }

  const level = parseInt(slider.value);
  const revision = ++intensitySaveRevision;
  updateIntensitySaveStatus("Saving…", "saving");
  clearTimeout(intensitySaveTimer);
  intensitySaveTimer = setTimeout(() => {
    intensitySaveChain = intensitySaveChain.then(async () => {
      if (level === lastSavedIntensity) {
        if (revision === intensitySaveRevision) {
          updateIntensitySaveStatus("Active now");
        }
        return;
      }
      try {
        await invoke("set_intensity", { level });
        lastSavedIntensity = level;
        if (revision === intensitySaveRevision) {
          updateIntensitySaveStatus("Applied now", "saved");
          refresh();
        }
      } catch {
        if (revision === intensitySaveRevision) {
          slider.value = lastSavedIntensity;
          updateIntensitySaveStatus("Not applied", "error");
        }
      }
    });
  }, delay);
}

slider.addEventListener("input", () => scheduleIntensitySave());
slider.addEventListener("change", () => scheduleIntensitySave(0));

startMonitoringButton.addEventListener("click", async () => {
  const setup = latestMonitoringState?.setup;
  if (setup !== "ready") {
    if (setup === "checking") return;

    startMonitoringButton.disabled = true;
    startMonitoringButton.textContent = "Checking…";
    try {
      await invoke("retry_monitoring_setup");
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
    let onboardingRemembered = false;
    try {
      localStorage.setItem("breather-onboarding-v1", "complete");
      onboardingRemembered = localStorage.getItem("breather-onboarding-v1") === "complete";
    } catch {}
    updateIntensitySaveStatus(
      onboardingRemembered ? "Active now" : "Active for this run",
      onboardingRemembered ? "saved" : "neutral",
    );
    latestMonitoringState = { ...latestMonitoringState, enabled: true };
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
