const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const root = path.resolve(__dirname, "..");
const app = fs.readFileSync(path.join(root, "ui", "app.js"), "utf8");
const html = fs.readFileSync(path.join(root, "ui", "index.html"), "utf8");
const lib = fs.readFileSync(path.join(root, "src-tauri", "src", "lib.rs"), "utf8");

test("every UI element reference exists in the shipped HTML", () => {
  const referencedIds = [...app.matchAll(/getElementById\("([^"]+)"\)/g)].map(
    (match) => match[1],
  );
  assert.ok(referencedIds.length > 20, "expected the dashboard and support controls");
  for (const id of referencedIds) {
    assert.match(html, new RegExp(`id=["']${id}["']`), `missing #${id}`);
  }
});

test("every desktop command used by the UI is registered", () => {
  const handlerBlock = lib.match(
    /invoke_handler\(tauri::generate_handler!\[([\s\S]*?)\]\)/,
  )?.[1];
  assert.ok(handlerBlock, "missing Tauri invoke handler registration");

  const expected = [
    "get_session_stats",
    "get_today_total",
    "get_monitoring_status",
    "get_intensity",
    "set_intensity",
    "enable_monitoring",
    "disable_monitoring",
    "show_onboarding_window",
    "retry_monitoring_setup",
    "reconnect_codex",
    "get_launch_at_login",
    "set_launch_at_login",
    "test_notification",
    "open_feedback_page",
    "clear_activity",
    "choose_diagnostics_destination",
    "get_diagnostics_snapshot",
    "export_diagnostics",
    "disconnect_codex",
    "open_codex_project",
  ];

  for (const command of expected) {
    assert.ok(app.includes(`"${command}"`), `UI never invokes ${command}`);
    assert.match(handlerBlock, new RegExp(`(?:(?:controls|codex_connection)::)?${command}\\b`));
  }
});

test("Start persists reminder strength before enabling monitoring", () => {
  const startHandler = app.slice(app.indexOf('startMonitoringButton.addEventListener("click"'));
  const saveIndex = startHandler.indexOf('invoke("set_intensity"');
  const enableIndex = startHandler.indexOf('invoke("enable_monitoring"');
  assert.ok(saveIndex >= 0 && enableIndex > saveIndex);
  assert.match(startHandler, /catch\s*\{/);
});

test("diagnostics require a privacy preview and an explicit destination", () => {
  const exportHandler = app.slice(app.indexOf("exportDiagnosticsButton.addEventListener"));
  const reader = app.slice(app.indexOf("async function readSafeDiagnostics"), app.indexOf("function makeFeedbackSummary"));
  assert.match(reader, /invoke\("get_diagnostics_snapshot"\)/);
  const previewIndex = exportHandler.indexOf("await readSafeDiagnostics()");
  const destinationIndex = exportHandler.indexOf('invoke("choose_diagnostics_destination"');
  const exportIndex = exportHandler.indexOf('invoke("export_diagnostics"');
  assert.ok(previewIndex >= 0 && destinationIndex > previewIndex && exportIndex > destinationIndex);

  for (const field of [
    "contains_prompt_content",
    "contains_file_or_project_paths",
    "contains_claude_session_identifiers",
    "contains_codex_session_identifiers",
    "contains_raw_application_logs",
    "uploaded_automatically",
  ]) {
    assert.match(reader, new RegExp(`${field}\\s*===\\s*false`));
  }
});

test("destructive support actions require a second click", () => {
  assert.match(app, /armDestructiveButton\(disconnectCodexButton/);
  assert.match(app, /armDestructiveButton\(clearHistoryButton/);
  assert.match(app, /setTimeout\(resetDestructiveButtons,\s*6000\)/);
});

test("Reconnect and failed-disconnect recovery use distinct commands", () => {
  assert.match(
    app,
    /setup\s*===\s*"disconnected"\s*\?\s*"reconnect_codex"\s*:\s*"retry_monitoring_setup"/,
  );

  const startHandler = app.slice(app.indexOf('startMonitoringButton.addEventListener("click"'));
  assert.match(startHandler, /invoke\(setupRecoveryCommand\(setup\)\)/);

  const repairHandler = app.slice(app.indexOf('repairSetupButton.addEventListener("click"'));
  assert.match(repairHandler, /invoke\(setupRecoveryCommand\(setup\)\)/);
  assert.match(repairHandler, /setup\s*===\s*"disconnect_error"/);
});

test("the shipped UI has no Claude control or invocation", () => {
  assert.doesNotMatch(html, /claude/i);
  assert.doesNotMatch(app, /["'](?:reconnect|disconnect)_claude["']/);
  assert.doesNotMatch(app, /["']claude_not_found["']/);
});

test("active monitoring can always be paused while setup needs attention", () => {
  assert.match(
    app,
    /!status\.configured\s*\|\|\s*\(!status\.enabled\s*&&\s*status\.setup\s*!==\s*"ready"\)/,
  );
});

test("a failed durable pause is reported as paused for the current run", () => {
  const toggleHandler = app.slice(app.indexOf('toggleMonitoringButton.addEventListener("click"'));
  assert.match(toggleHandler, /latestMonitoringState\?\.enabled\s*===\s*false/);
  assert.match(toggleHandler, /PAUSE_RESTART_WARNING/);
  assert.match(app, /If you quit and reopen it, monitoring may turn back on/);
});

test("a user can disconnect Codex before accepting monitoring", () => {
  const supportRefresh = app.slice(app.indexOf("function renderSupportStatus(status)"));
  const disconnectRule = supportRefresh.match(
    /disconnectCodexButton\.disabled\s*=([\s\S]*?);/,
  )?.[1];
  assert.ok(disconnectRule, "missing Disconnect availability rule");
  assert.doesNotMatch(disconnectRule, /configured/);
  assert.match(disconnectRule, /status\.setup\s*===\s*"checking"/);
  assert.match(disconnectRule, /status\.setup\s*===\s*"disconnected"/);
});

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((onResolve, onReject) => {
    resolve = onResolve;
    reject = onReject;
  });
  return { promise, resolve, reject };
}

function createUi({ monitoring = {}, stored = {} } = {}) {
  const elements = new Map();
  const documentListeners = new Map();
  const timers = new Map();
  const handlers = new Map();
  const calls = [];
  let timerId = 0;
  for (const [, id] of html.matchAll(/id="([^"]+)"/g)) {
    let textContent = "";
    const listeners = new Map();
    elements.set(id, {
      history: [],
      get textContent() { return textContent; },
      set textContent(value) {
        textContent = String(value);
        this.history.push(textContent);
      },
      style: {},
      dataset: {},
      value: id === "intensity-slider" ? "50" : "",
      disabled: false,
      hidden: false,
      addEventListener: (type, callback) => listeners.set(type, callback),
      dispatch: (type) => listeners.get(type)?.({}),
      focus() {},
    });
  }
  const backend = {
    session: { duration_minutes: 12, interaction_count: 6, character: "fresh" },
    today: 22,
    monitoring: {
      configured: true, enabled: true, tracking: false, setup: "ready",
      app_version: "0.2.0", history: "ready", last_signal_at: null,
      provider: "codex", ...monitoring,
    },
    intensity: 50,
  };
  const defaults = {
    get_session_stats: () => backend.session,
    get_today_total: () => backend.today,
    get_monitoring_status: () => ({ ...backend.monitoring }),
    get_intensity: () => backend.intensity,
    set_intensity: ({ level }) => { backend.intensity = level; },
    get_launch_at_login: () => false,
    disable_monitoring: () => { backend.monitoring.enabled = false; },
    enable_monitoring: () => {
      backend.monitoring.enabled = true;
      backend.monitoring.configured = true;
    },
  };
  const context = vm.createContext({
    window: {
      __TAURI__: {
        core: {
          invoke: async (command, args) => {
            calls.push({ command, args });
            return (handlers.get(command) || defaults[command] || (() => {}))(args);
          },
        },
        event: { listen() {} },
      },
      createBlobSVG: (state) => state,
    },
    document: {
      getElementById: (id) => elements.get(id),
      addEventListener: (type, callback) => documentListeners.set(type, callback),
    },
    localStorage: {
      getItem: (key) => stored[key] ?? null,
      setItem: (key, value) => { stored[key] = value; },
    },
    setTimeout(callback, delay) {
      const id = ++timerId;
      timers.set(id, { callback, delay });
      return id;
    },
    clearTimeout: (id) => timers.delete(id),
    setInterval() {},
  });
  vm.runInContext(app, context);
  return {
    backend, handlers, calls,
    element: (id) => elements.get(id),
    key: (key) => documentListeners.get("keydown")?.({ key }),
    call: (source) => vm.runInContext(source, context),
    flush: () => new Promise((resolve) => setImmediate(resolve)),
    runTimers(maxDelay = Infinity) {
      for (const [id, timer] of [...timers]) {
        if (timer.delay <= maxDelay) {
          timers.delete(id);
          timer.callback();
        }
      }
    },
  };
}

test("transient read failures preserve last good fields, but a confirmed empty session clears them", async () => {
  const ui = createUi();
  await ui.flush();
  assert.equal(ui.element("monitoring-status").textContent, "Monitoring");
  assert.equal(ui.element("session-value").textContent, "12m");
  assert.equal(ui.element("interactions-value").textContent, "6");

  ui.handlers.set("get_session_stats", () => { throw new Error("temporary"); });
  ui.handlers.set("get_monitoring_status", () => { throw new Error("temporary"); });
  ui.backend.today = 27;
  await ui.call("refresh()");
  assert.equal(ui.element("session-value").textContent, "12m");
  assert.equal(ui.element("interactions-value").textContent, "6");
  assert.equal(ui.element("today-value").textContent, "27m");
  assert.equal(ui.element("monitoring-status").textContent, "Monitoring");

  ui.handlers.clear();
  ui.backend.session = null;
  ui.backend.today = 0;
  await ui.call("refresh()");
  assert.equal(ui.element("session-value").textContent, "—");
  assert.equal(ui.element("interactions-value").textContent, "—");
  assert.equal(ui.element("today-value").textContent, "—");
});

test("the desktop's empty-session response clears the last activity without resetting today", async () => {
  const ui = createUi();
  await ui.flush();
  ui.runTimers(300);
  assert.equal(ui.element("blob-container").innerHTML, "fresh");

  ui.backend.session = { active: false, character: "idle" };
  await ui.call("refresh()");
  ui.runTimers(300);
  assert.equal(ui.element("session-value").textContent, "—");
  assert.equal(ui.element("interactions-value").textContent, "—");
  assert.equal(ui.element("blob-container").innerHTML, "calm");
  assert.equal(ui.element("today-value").textContent, "22m");
  assert.equal(ui.element("monitoring-status").textContent, "Monitoring");
});

test("malformed session responses leave the last good reading and illustration intact", async () => {
  const ui = createUi();
  await ui.flush();
  for (const invalid of [
    undefined, {}, { active: false }, { duration_minutes: 3 },
    { duration_minutes: -1, interaction_count: 9, character: "tired" },
    { duration_minutes: 3, interaction_count: "9", character: "tired" },
  ]) {
    ui.backend.session = invalid;
    await ui.call("refresh()");
    ui.runTimers(300);
    assert.equal(ui.element("session-value").textContent, "12m");
    assert.equal(ui.element("interactions-value").textContent, "6");
    assert.equal(ui.element("blob-container").innerHTML, "fresh");
  }
});

test("refreshes coalesce and an old response cannot paint over a newer pause", async () => {
  const ui = createUi();
  await ui.flush();
  const oldStatus = deferred();
  ui.handlers.set("get_monitoring_status", () => oldStatus.promise);
  const oldRefresh = ui.call("refresh()");
  const before = ui.calls.filter(({ command }) => command === "get_monitoring_status").length;
  const textHistory = ui.element("monitoring-status").history;
  textHistory.length = 0;
  ui.backend.monitoring.enabled = false;
  const pauseRefresh = ui.call("refresh()");
  ui.call("refresh()");
  assert.equal(
    ui.calls.filter(({ command }) => command === "get_monitoring_status").length,
    before,
    "a second request must wait for the current pass",
  );
  ui.handlers.delete("get_monitoring_status");
  oldStatus.resolve({ ...ui.backend.monitoring, enabled: true, tracking: true });
  await Promise.all([oldRefresh, pauseRefresh]);
  assert.deepEqual(textHistory, ["Paused"]);
  assert.equal(ui.element("intensity-save-status").textContent, "");
  assert.equal(
    ui.calls.filter(({ command }) => command === "get_monitoring_status").length,
    before + 1,
    "several queued refreshes need only one fresh pass",
  );
});

test("slider feedback is quiet by default and briefly acknowledges a paused adjustment", async () => {
  const ui = createUi();
  await ui.flush();
  ui.element("open-support").dispatch("click");
  await ui.flush();
  assert.equal(ui.element("support-monitoring").textContent, "Monitoring");
  await ui.element("toggle-monitoring").dispatch("click");
  assert.equal(ui.backend.monitoring.enabled, false);
  assert.equal(ui.element("support-monitoring").textContent, "Paused");
  assert.equal(ui.element("intensity-save-status").textContent, "");

  const slider = ui.element("intensity-slider");
  slider.value = "72";
  slider.dispatch("change");
  ui.runTimers(0);
  await ui.flush();
  assert.equal(ui.backend.intensity, 72);
  assert.equal(ui.element("intensity-save-status").textContent, "Updated");
  assert.equal(ui.backend.monitoring.enabled, false);

  await ui.call("refresh()");
  assert.equal(ui.element("intensity-save-status").textContent, "Updated");
  ui.runTimers(1800);
  assert.equal(ui.element("intensity-save-status").textContent, "");

  await ui.element("toggle-monitoring").dispatch("click");
  assert.equal(ui.element("intensity-save-status").textContent, "");
  assert.equal(ui.element("support-monitoring").textContent, "Monitoring");
});

test("a failed slider save restores the prior setting and reports that it was not saved", async () => {
  const ui = createUi();
  await ui.flush();
  ui.backend.monitoring.enabled = false;
  await ui.call("refresh()");
  ui.handlers.set("set_intensity", () => { throw new Error("disk full"); });
  const slider = ui.element("intensity-slider");
  slider.value = "72";
  slider.dispatch("change");
  ui.runTimers(0);
  await ui.flush();
  assert.equal(Number(slider.value), 50);
  assert.equal(ui.element("intensity-save-status").textContent, "Previous level kept");
  await ui.call("refresh()");
  assert.equal(ui.element("intensity-save-status").textContent, "Previous level kept");
});

test("incoming activity does not introduce a second monitoring label", async () => {
  const ui = createUi();
  await ui.flush();
  ui.element("open-support").dispatch("click");
  await ui.flush();
  for (const tracking of [true, false, true]) {
    ui.backend.monitoring.tracking = tracking;
    await ui.call("refresh()");
    assert.equal(ui.element("monitoring-status").textContent, "Monitoring");
    assert.equal(ui.element("support-monitoring").textContent, "Monitoring");
    assert.equal(ui.element("intensity-save-status").textContent, "");
  }
});

test("attention illustration overrides session activity and recovers to the latest character", async () => {
  const ui = createUi();
  await ui.flush();
  ui.runTimers(300);
  assert.equal(ui.element("blob-container").innerHTML, "fresh");
  for (const setup of ["error", "disconnect_error", "codex_not_found"]) {
    ui.backend.monitoring.setup = setup;
    await ui.call("refresh()");
    ui.runTimers(300);
    assert.equal(ui.element("blob-container").innerHTML, "attention");
  }
  ui.backend.session.character = "tired";
  await ui.call("refresh()");
  ui.runTimers(300);
  assert.equal(ui.element("blob-container").innerHTML, "attention");
  ui.backend.monitoring.setup = "ready";
  await ui.call("refresh()");
  ui.runTimers(300);
  assert.equal(ui.element("blob-container").innerHTML, "tired");
});

test("ordinary pause and intentional disconnect are not error illustrations", async () => {
  const ui = createUi();
  await ui.flush();
  ui.backend.monitoring.enabled = false;
  for (const setup of ["ready", "disconnected"]) {
    ui.backend.monitoring.setup = setup;
    await ui.call("refresh()");
    ui.runTimers(300);
    assert.equal(ui.element("blob-container").innerHTML, "fresh");
  }
});

test("failed pause keeps paused state visible and explains restart risk", async () => {
  const ui = createUi();
  await ui.flush();
  ui.element("open-support").dispatch("click");
  await ui.flush();
  ui.handlers.set("disable_monitoring", () => {
    ui.backend.monitoring.enabled = false;
    ui.backend.monitoring.history = "write_pending";
    throw new Error("disk full");
  });
  await ui.element("toggle-monitoring").dispatch("click");
  ui.runTimers(300);
  assert.equal(ui.element("blob-container").innerHTML, "attention");
  assert.equal(ui.element("monitoring-status").textContent, "Paused · Keep Breather open");
  assert.equal(ui.element("support-monitoring").textContent, "Paused");
  assert.equal(ui.element("support-history").textContent, "Retrying save");
  assert.match(ui.element("support-feedback").textContent, /monitoring may turn back on/);
  ui.element("close-support").dispatch("click");
  ui.element("open-support").dispatch("click");
  await ui.flush();
  assert.match(ui.element("support-feedback").textContent, /monitoring may turn back on/);
  for (const history of ["protected", "ready"]) {
    ui.backend.monitoring.history = history;
    await ui.call("refresh()");
    ui.runTimers(300);
    assert.equal(ui.element("blob-container").innerHTML, history === "protected" ? "attention" : "fresh");
    assert.equal(ui.backend.monitoring.enabled, false);
  }
  assert.equal(ui.element("monitoring-status").textContent, "Paused");
  assert.equal(ui.element("support-feedback").textContent, "Breather will stay paused when reopened.");
});

test("general storage trouble does not claim a durable pause will be lost", async () => {
  const ui = createUi();
  await ui.flush();
  ui.backend.monitoring.enabled = false;
  for (const history of ["write_pending", "protected"]) {
    ui.backend.monitoring.history = history;
    await ui.call("refresh()");
    ui.element("open-support").dispatch("click");
    await ui.flush();
    assert.equal(ui.element("monitoring-status").textContent, "Paused · Check Help");
    assert.doesNotMatch(ui.element("support-feedback").textContent, /reopen|retry/i);
  }
});

test("an old success timer cannot hide the next adjustment or its error", async () => {
  const ui = createUi();
  await ui.flush();
  const slider = ui.element("intensity-slider");
  slider.value = "60";
  slider.dispatch("change");
  ui.runTimers(0);
  await ui.flush();
  assert.equal(ui.element("intensity-save-status").textContent, "Updated");
  const nextSave = deferred();
  ui.handlers.set("set_intensity", () => nextSave.promise);
  slider.value = "72";
  slider.dispatch("change");
  ui.runTimers(1800);
  await ui.flush();
  assert.equal(ui.element("intensity-save-status").textContent, "Updating…");
  nextSave.reject(new Error("disk full"));
  await ui.flush();
  ui.runTimers(1800);
  assert.equal(Number(slider.value), 60);
  assert.equal(ui.element("intensity-save-status").textContent, "Previous level kept");
});

test("a successful resume clears a previously failed pause warning", async () => {
  const ui = createUi();
  await ui.flush();
  ui.element("open-support").dispatch("click");
  await ui.flush();
  ui.handlers.set("disable_monitoring", () => {
    ui.backend.monitoring.enabled = false;
    ui.backend.monitoring.history = "write_pending";
    throw new Error("disk full");
  });
  await ui.element("toggle-monitoring").dispatch("click");
  ui.backend.monitoring.history = "ready";
  await ui.element("toggle-monitoring").dispatch("click");
  assert.equal(ui.element("monitoring-status").textContent, "Monitoring");
  assert.equal(ui.element("support-feedback").textContent, "Monitoring resumed.");
  ui.element("close-support").dispatch("click");
  ui.element("open-support").dispatch("click");
  await ui.flush();
  assert.doesNotMatch(ui.element("support-feedback").textContent, /reopen|turn back on/);
});

test("a recovered connection cancels a stale attention transition", async () => {
  const ui = createUi();
  await ui.flush();
  ui.backend.monitoring.setup = "error";
  await ui.call("refresh()");
  ui.backend.monitoring.setup = "ready";
  ui.backend.session = null;
  await ui.call("refresh()");
  ui.runTimers(300);
  assert.equal(ui.element("blob-container").innerHTML, "calm");
  assert.equal(ui.element("blob-container").style.opacity, "1");
});

test("a previously enabled monitor waits neutrally for Codex without claiming setup must be repeated", async () => {
  const ui = createUi({ monitoring: { setup: "review_required" } });
  await ui.flush();
  ui.runTimers(300);
  assert.equal(ui.element("monitoring-status").textContent, "Waiting for Codex");
  assert.equal(ui.element("monitoring-status").dataset.tone, "checking");
  assert.equal(ui.element("blob-container").innerHTML, "calm");
  assert.equal(ui.element("start-monitoring").hidden, false);
  assert.equal(ui.element("start-monitoring").disabled, true);
  assert.equal(ui.element("start-monitoring").textContent, "Waiting for Codex");

  ui.element("open-support").dispatch("click");
  await ui.flush();
  assert.equal(ui.element("support-monitoring").textContent, "Waiting for Codex");
  assert.equal(ui.element("support-codex").textContent, "Waiting for Codex");
  assert.match(ui.element("support-feedback").textContent, /local Codex task and wait for the reply.*Settings → Hooks/);
  assert.doesNotMatch(ui.element("support-feedback").textContent, /review Breather/);
  assert.equal(ui.element("toggle-monitoring").disabled, false, "previously enabled monitoring remains pausable");
  assert.equal(ui.element("disconnect-codex").disabled, false, "review can be declined by disconnecting");

  const before = ui.calls.length;
  await ui.element("start-monitoring").dispatch("click");
  assert.equal(ui.calls.length, before, "an untrusted setup cannot start or repair via the disabled Start button");

  ui.backend.monitoring.setup = "ready";
  ui.backend.monitoring.last_signal_at = Date.now();
  await ui.call("refresh()");
  assert.equal(ui.element("monitoring-status").textContent, "Monitoring");
  assert.equal(ui.element("support-feedback").textContent, "Codex connected.");
  assert.equal(ui.calls.some(({ command }) => command === "enable_monitoring"), false);
});

function assertReadyToConnect(ui) {
  assert.equal(ui.element("monitoring-status").textContent, "Not started");
  assert.equal(ui.element("connect-codex").hidden, false);
  assert.equal(ui.element("connect-codex").textContent, "Connect Codex");
  assert.equal(ui.element("connect-codex").disabled, false);
  assert.equal(ui.element("start-monitoring").hidden, true);
  assert.equal(ui.element("start-monitoring").disabled, true);
}

function assertAwaitingFirstStart(ui) {
  assert.equal(ui.element("monitoring-status").textContent, "Ready to start");
  assert.equal(ui.element("monitoring-status").dataset.tone, "checking");
  assert.equal(ui.element("connect-codex").hidden, true);
  assert.equal(ui.element("connect-codex").disabled, true);
  assert.equal(ui.element("start-monitoring").hidden, false);
  assert.equal(ui.element("start-monitoring").textContent, "Start monitoring");
  assert.equal(ui.element("start-monitoring").disabled, false);
  assert.equal(ui.element("connection-card").hidden, true);
  assert.equal(ui.element("activity-card").hidden, false);
  assert.equal(ui.element("intensity-group").hidden, false);
  assert.equal(ui.backend.monitoring.configured, false);
  assert.equal(ui.backend.monitoring.enabled, false);
  assert.equal(ui.calls.some(({ command }) => ["set_intensity", "enable_monitoring"].includes(command)), false);
}

test("the first Codex signal alone does not start monitoring", async () => {
  const ui = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false } });
  await ui.flush();
  assertReadyToConnect(ui);
  ui.element("open-support").dispatch("click");
  await ui.flush();
  assert.equal(ui.element("support-monitoring").textContent, "Not started");
  assert.match(ui.element("support-feedback").textContent, /Settings → Hooks/);
  assert.match(ui.element("support-feedback").textContent, /Start monitoring/);
  assert.equal(ui.element("toggle-monitoring").disabled, true);

  ui.backend.monitoring.setup = "ready";
  ui.backend.monitoring.last_signal_at = Date.now();
  await ui.call("refresh()");
  assert.equal(ui.element("support-codex").textContent, "Connected");
  assert.equal(ui.element("support-last-signal").textContent, "Just now");
  assert.match(ui.element("support-feedback").textContent, /Codex connected/i);
  assert.match(ui.element("support-feedback").textContent, /Start monitoring/);
  assert.equal(ui.element("toggle-monitoring").disabled, true);
  await ui.element("toggle-monitoring").dispatch("click");
  ui.element("close-support").dispatch("click");
  assertAwaitingFirstStart(ui);

  ui.element("intensity-slider").value = "64";
  await ui.element("start-monitoring").dispatch("click");
  await ui.flush();
  assert.equal(ui.backend.monitoring.enabled, true);
  assert.equal(ui.backend.monitoring.configured, true);
  assert.equal(ui.backend.intensity, 64);
  assert.equal(ui.element("monitoring-status").textContent, "Monitoring");
});

test("Connect Codex ends at Ready to start until the user explicitly starts with default strength", async () => {
  const ui = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false } });
  await ui.flush();
  assert.equal(ui.element("connection-card").hidden, true);
  assertReadyToConnect(ui);
  await ui.element("connect-codex").dispatch("click");
  assert.equal(ui.element("connection-card").hidden, false);
  assert.match(html, /Trust only \.breather\/codex\.sh \(4 hooks\)/);
  assert.match(html, /class="connection-steps".*?local Codex task.*?After the reply, click Start monitoring.*?<\/ol>/s);
  assert.equal(ui.element("activity-card").hidden, true);
  assert.equal(ui.element("intensity-group").hidden, true);
  assert.equal(ui.element("start-monitoring").hidden, true);
  assert.equal(ui.element("start-monitoring").disabled, true);
  assert.equal(ui.element("connect-codex").disabled, true);
  assert.equal(ui.element("connect-codex").textContent, "Waiting for Codex");
  assert.equal(ui.element("cancel-connection").disabled, false);
  assert.equal(ui.element("monitoring-status").textContent, "Connect Codex");
  assert.equal(ui.calls.some(({ command }) => command === "enable_monitoring"), false);

  await ui.element("connect-codex").dispatch("click");
  ui.backend.monitoring.setup = "ready";
  await ui.call("refresh()");
  await ui.call("refresh()");
  ui.runTimers();
  await ui.flush();
  assertAwaitingFirstStart(ui);

  await ui.element("start-monitoring").dispatch("click");
  await ui.flush();
  const actions = ui.calls.filter(({ command }) => ["set_intensity", "enable_monitoring"].includes(command));
  assert.deepEqual(actions.map(({ command }) => command), ["set_intensity", "enable_monitoring"]);
  assert.equal(actions[0].args.level, 50);
  assert.equal(ui.backend.monitoring.enabled, true);
  assert.equal(ui.element("connection-card").hidden, true);
  assert.equal(ui.element("activity-card").hidden, false);
  assert.equal(ui.element("intensity-group").hidden, false);
  assert.equal(ui.element("monitoring-status").textContent, "Monitoring");
});

test("a delayed Connect click arriving after Codex becomes ready cannot act as Start", async () => {
  const ui = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false } });
  await ui.flush();
  assertReadyToConnect(ui);
  const connect = ui.element("connect-codex");
  ui.backend.monitoring.setup = "ready";
  await ui.call("refresh()");
  await connect.dispatch("click");
  await ui.flush();
  assertAwaitingFirstStart(ui);
});

test("connecting preserves the selected strength without saving it before Start", async () => {
  const ui = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false } });
  await ui.flush();
  const slider = ui.element("intensity-slider");
  slider.value = "71";
  slider.dispatch("change");
  await ui.element("connect-codex").dispatch("click");
  ui.backend.monitoring.setup = "ready";
  await ui.call("refresh()");
  ui.runTimers();
  await ui.flush();
  assertAwaitingFirstStart(ui);
  assert.equal(slider.value, "71");
  await ui.element("start-monitoring").dispatch("click");
  assert.equal(ui.backend.intensity, 71);
  assert.equal(ui.backend.monitoring.enabled, true);
});

test("Not now, Escape, and opening Help dismiss the connection guide without starting", async () => {
  for (const cancel of [
    (ui) => ui.element("cancel-connection").dispatch("click"),
    (ui) => ui.key("Escape"),
    (ui) => ui.element("open-support").dispatch("click"),
  ]) {
    const ui = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false } });
    await ui.flush();
    await ui.element("connect-codex").dispatch("click");
    cancel(ui);
    assert.equal(ui.element("connection-card").hidden, true);
    assertReadyToConnect(ui);
    ui.backend.monitoring.setup = "ready";
    await ui.call("refresh()");
    await ui.flush();
    assertAwaitingFirstStart(ui);
  }
});

test("opening the connection guide never authorizes monitoring in a new window", async () => {
  const stored = {};
  const first = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false }, stored });
  await first.flush();
  await first.element("connect-codex").dispatch("click");
  assert.deepEqual(stored, {});
  const next = createUi({ monitoring: { setup: "ready", configured: false, enabled: false }, stored });
  await next.flush();
  assertAwaitingFirstStart(next);
});

test("empty-list recovery opens only a chosen project and still waits for a real connection", async () => {
  const ui = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false } });
  ui.handlers.set("open_codex_project", () => true);
  await ui.flush();
  await ui.element("open-codex-project").dispatch("click");
  assert.equal(ui.calls.some(({ command }) => command === "open_codex_project"), false);
  await ui.element("connect-codex").dispatch("click");
  await ui.element("open-codex-project").dispatch("click");
  assert.equal(ui.calls.filter(({ command }) => command === "open_codex_project").length, 1);
  assert.equal(ui.element("connection-card").hidden, false);
  assert.equal(ui.element("connection-copy").textContent, "Project opened. Reload Hooks in Codex.");
  assert.equal(ui.calls.some(({ command }) => ["retry_monitoring_setup", "enable_monitoring"].includes(command)), false);
  assert.equal(ui.backend.monitoring.enabled, false);
  ui.backend.monitoring.setup = "ready";
  await ui.call("refresh()");
  assertAwaitingFirstStart(ui);
});

test("cancelling a folder picker leaves monitoring off when the connection became ready", async () => {
  const ui = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false } });
  const picker = deferred();
  ui.handlers.set("open_codex_project", () => picker.promise);
  await ui.flush();
  await ui.element("connect-codex").dispatch("click");
  const opening = ui.element("open-codex-project").dispatch("click");
  ui.backend.monitoring.setup = "ready";
  await ui.call("refresh()");
  picker.resolve(false);
  await opening;
  await ui.flush();
  assertAwaitingFirstStart(ui);
});

test("project-opening failures never retry or start monitoring automatically", async () => {
  const ui = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false } });
  ui.handlers.set("open_codex_project", () => { throw new Error("launcher unavailable"); });
  await ui.flush();
  await ui.element("connect-codex").dispatch("click");
  await ui.element("open-codex-project").dispatch("click");
  assert.equal(ui.element("connection-card").hidden, true);
  assert.equal(ui.element("intensity-save-status").textContent, "Couldn’t open Codex");
  assertReadyToConnect(ui);
  ui.backend.monitoring.setup = "ready";
  await ui.call("refresh()");
  assertAwaitingFirstStart(ui);
  assert.equal(ui.calls.filter(({ command }) => command === "open_codex_project").length, 1);
  await ui.element("start-monitoring").dispatch("click");
  assert.equal(ui.backend.monitoring.enabled, true);
});

test("repeated project clicks cannot overlap and Not now remains effective while opening", async () => {
  const ui = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false } });
  const picker = deferred();
  ui.handlers.set("open_codex_project", () => picker.promise);
  await ui.flush();
  await ui.element("connect-codex").dispatch("click");
  const opening = ui.element("open-codex-project").dispatch("click");
  await ui.call("refresh()");
  await ui.element("open-codex-project").dispatch("click");
  await ui.element("repair-setup").dispatch("click");
  await ui.element("connect-codex").dispatch("click");
  await ui.element("start-monitoring").dispatch("click");
  assert.equal(ui.calls.filter(({ command }) => command === "open_codex_project").length, 1);
  assert.equal(ui.element("open-support").disabled, true);
  assert.equal(ui.element("start-monitoring").disabled, true);
  assert.equal(ui.element("cancel-connection").disabled, false);
  ui.element("cancel-connection").dispatch("click");
  ui.backend.monitoring.setup = "ready";
  await ui.call("refresh()");
  picker.resolve(true);
  await opening;
  await ui.flush();
  assertAwaitingFirstStart(ui);
  assert.equal(ui.element("open-support").disabled, false);
});

test("connection during project selection waits for explicit Start even after the picker succeeds", async () => {
  const ui = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false } });
  const picker = deferred();
  ui.handlers.set("open_codex_project", () => picker.promise);
  await ui.flush();
  await ui.element("connect-codex").dispatch("click");
  const opening = ui.element("open-codex-project").dispatch("click");
  ui.backend.monitoring.setup = "ready";
  await ui.call("refresh()");
  await ui.call("refresh()");
  assert.equal(ui.element("start-monitoring").disabled, true);
  await ui.element("start-monitoring").dispatch("click");
  assert.equal(ui.calls.some(({ command }) => command === "enable_monitoring"), false);
  picker.resolve(true);
  await opening;
  await ui.flush();
  assertAwaitingFirstStart(ui);
  await ui.element("start-monitoring").dispatch("click");
  assert.equal(ui.calls.filter(({ command }) => command === "enable_monitoring").length, 1);
  assert.equal(ui.backend.monitoring.enabled, true);
});

test("project recovery from Help neither reinstalls hooks nor changes the monitoring choice", async () => {
  for (const configured of [false, true]) {
    const ui = createUi({ monitoring: { setup: "review_required", configured, enabled: false } });
    const picker = deferred();
    ui.handlers.set("open_codex_project", () => picker.promise);
    await ui.flush();
    ui.element("open-support").dispatch("click");
    await ui.flush();
    assert.equal(ui.element("repair-setup").textContent, "Open Codex project");
    const opening = ui.element("repair-setup").dispatch("click");
    await ui.call("refresh()");
    assert.equal(ui.element("repair-setup").disabled, true);
    await ui.element("repair-setup").dispatch("click");
    picker.resolve(true);
    await opening;
    ui.backend.monitoring.setup = "ready";
    await ui.call("refresh()");
    assert.match(ui.element("support-feedback").textContent, /Codex connected/);
    assert.equal(ui.element("support-feedback").textContent.includes("Start monitoring"), !configured);
    assert.equal(ui.calls.filter(({ command }) => command === "open_codex_project").length, 1);
    assert.equal(ui.calls.some(({ command }) => ["retry_monitoring_setup", "enable_monitoring"].includes(command)), false);
    assert.equal(ui.backend.monitoring.enabled, false);
    assert.equal(ui.backend.monitoring.configured, configured);
  }
});

test("recovering from setup or storage trouble during project opening leaves monitoring off", async () => {
  for (const trouble of [{ setup: "disconnected" }, { setup: "error" }, { history: "protected" }]) {
    const ui = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false } });
    const picker = deferred();
    ui.handlers.set("open_codex_project", () => picker.promise);
    await ui.flush();
    await ui.element("connect-codex").dispatch("click");
    const opening = ui.element("open-codex-project").dispatch("click");
    Object.assign(ui.backend.monitoring, trouble);
    await ui.call("refresh()");
    Object.assign(ui.backend.monitoring, { setup: "ready", history: "ready" });
    picker.resolve(true);
    await opening;
    await ui.call("refresh()");
    await ui.flush();
    assertAwaitingFirstStart(ui);
  }
});

test("setup or storage trouble dismisses the guide and recovery never enables monitoring", async () => {
  for (const trouble of [
    { setup: "error" }, { setup: "disconnected" }, { setup: "disconnect_error" },
    { setup: "codex_not_found" }, { setup: "checking" },
    { history: "write_pending" }, { history: "protected" },
    { configured: true, enabled: false },
  ]) {
    const ui = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false } });
    await ui.flush();
    await ui.element("connect-codex").dispatch("click");
    Object.assign(ui.backend.monitoring, trouble);
    await ui.call("refresh()");
    assert.equal(ui.element("connection-card").hidden, true);
    Object.assign(ui.backend.monitoring, { setup: "ready", history: "ready" });
    await ui.call("refresh()");
    await ui.flush();
    assert.equal(ui.calls.some(({ command }) => command === "enable_monitoring"), false);
  }
});

test("repeated ready signals during Start cannot cause duplicate saves or enables", async () => {
  const ui = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false } });
  await ui.flush();
  const save = deferred();
  ui.handlers.set("set_intensity", () => save.promise);
  await ui.element("connect-codex").dispatch("click");
  ui.backend.monitoring.setup = "ready";
  await ui.call("refresh()");
  assertAwaitingFirstStart(ui);
  const starting = ui.element("start-monitoring").dispatch("click");
  await ui.call("refresh()");
  await ui.element("start-monitoring").dispatch("click");
  assert.equal(ui.element("start-monitoring").textContent, "Starting…");
  assert.equal(ui.element("open-support").disabled, true);
  assert.equal(ui.calls.filter(({ command }) => command === "set_intensity").length, 1);
  assert.equal(ui.calls.some(({ command }) => command === "enable_monitoring"), false);
  save.resolve();
  await starting;
  await ui.flush();
  assert.equal(ui.calls.filter(({ command }) => command === "enable_monitoring").length, 1);
  assert.equal(ui.element("open-support").disabled, false);
});

test("Start rechecks the connection and storage after saving strength", async () => {
  for (const trouble of [{ setup: "disconnected" }, { history: "protected" }]) {
    const ui = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false } });
    await ui.flush();
    const save = deferred();
    ui.handlers.set("set_intensity", () => save.promise);
    await ui.element("connect-codex").dispatch("click");
    ui.backend.monitoring.setup = "ready";
    await ui.call("refresh()");
    assertAwaitingFirstStart(ui);
    const starting = ui.element("start-monitoring").dispatch("click");
    assert.equal(ui.calls.filter(({ command }) => command === "set_intensity").length, 1);
    Object.assign(ui.backend.monitoring, trouble);
    await ui.call("refresh()");
    save.resolve();
    await starting;
    await ui.flush();
    Object.assign(ui.backend.monitoring, { setup: "ready", history: "ready" });
    await ui.call("refresh()");
    assert.equal(ui.calls.some(({ command }) => command === "enable_monitoring"), false);
    assert.equal(ui.element("connection-card").hidden, true);
    assert.equal(ui.element("start-monitoring").disabled, false);
  }
});

test("a failed first Start needs a new click, not an automatic retry", async () => {
  for (const command of ["set_intensity", "enable_monitoring"]) {
    const ui = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false } });
    await ui.flush();
    ui.handlers.set(command, () => { throw new Error("unavailable"); });
    await ui.element("connect-codex").dispatch("click");
    ui.backend.monitoring.setup = "ready";
    await ui.call("refresh()");
    assertAwaitingFirstStart(ui);
    await ui.element("start-monitoring").dispatch("click");
    await ui.flush();
    assert.equal(ui.element("connection-card").hidden, true);
    assert.equal(ui.element("intensity-save-status").textContent, "Couldn’t start");
    assert.equal(ui.element("start-monitoring").disabled, false);
    await ui.call("refresh()");
    assert.equal(ui.calls.filter((call) => call.command === command).length, 1);
    assert.equal(ui.backend.monitoring.enabled, false);
    ui.handlers.delete(command);
    await ui.element("start-monitoring").dispatch("click");
    assert.equal(ui.backend.monitoring.enabled, true);
  }
});

test("neither a legacy Claude onboarding hint nor a Codex UI hint authorizes monitoring", async () => {
  for (const key of ["breather-onboarding-v1", "breather-codex-onboarding-v1"]) {
    const ui = createUi({
      monitoring: { configured: false, enabled: false },
      stored: { [key]: "complete" },
    });
    await ui.flush();
    assertAwaitingFirstStart(ui);
    ui.element("intensity-slider").value = "72";
    ui.element("intensity-slider").dispatch("change");
    ui.runTimers();
    await ui.flush();
    assert.equal(ui.calls.some(({ command }) => command === "set_intensity"), false);
  }
});

test("a paused monitor cannot resume while Codex review is pending", async () => {
  const ui = createUi({ monitoring: { setup: "review_required", enabled: false } });
  await ui.flush();
  ui.element("open-support").dispatch("click");
  await ui.flush();
  assert.equal(ui.element("toggle-monitoring").disabled, true);
  await ui.element("toggle-monitoring").dispatch("click");
  assert.equal(ui.calls.some(({ command }) => command === "enable_monitoring"), false);
  assert.equal(ui.backend.monitoring.enabled, false);

  ui.backend.monitoring.setup = "ready";
  ui.backend.monitoring.last_signal_at = Date.now();
  await ui.call("refresh()");
  assert.equal(ui.element("monitoring-status").textContent, "Paused");
  assert.equal(ui.element("toggle-monitoring").disabled, false);
  assert.equal(ui.element("start-monitoring").textContent, "Resume monitoring");
  assert.equal(ui.backend.monitoring.enabled, false);
  assert.equal(ui.calls.some(({ command }) => command === "enable_monitoring"), false);
});

test("reconnecting Codex presents review instructions without claiming it is ready or resuming", async () => {
  const ui = createUi({ monitoring: { setup: "disconnected", enabled: false } });
  ui.handlers.set("reconnect_codex", () => { ui.backend.monitoring.setup = "review_required"; });
  await ui.flush();
  assert.equal(ui.element("start-monitoring").textContent, "Reconnect Codex");
  ui.element("open-support").dispatch("click");
  await ui.flush();
  await ui.element("repair-setup").dispatch("click");
  assert.equal(ui.calls.filter(({ command }) => command === "reconnect_codex").length, 1);
  assert.equal(ui.calls.some(({ command }) => command === "enable_monitoring"), false);
  assert.equal(ui.backend.monitoring.enabled, false);
  assert.equal(ui.element("monitoring-status").textContent, "Waiting for Codex");
  assert.match(ui.element("support-feedback").textContent, /Settings → Hooks/);
  assert.doesNotMatch(ui.element("support-feedback").textContent, /ready|reconnected/i);
});

test("missing Codex offers setup recovery with no Claude commands", async () => {
  const ui = createUi({ monitoring: { setup: "codex_not_found", configured: false, enabled: false } });
  ui.handlers.set("retry_monitoring_setup", () => { ui.backend.monitoring.setup = "review_required"; });
  await ui.flush();
  assert.equal(ui.element("monitoring-status").textContent, "Open Codex to connect");
  assert.equal(ui.element("start-monitoring").textContent, "Retry setup");
  await ui.element("start-monitoring").dispatch("click");
  assert.equal(ui.element("monitoring-status").textContent, "Not started");
  assert.equal(ui.element("connect-codex").textContent, "Connect Codex");
  ui.backend.monitoring.setup = "ready";
  await ui.call("refresh()");
  assertAwaitingFirstStart(ui);
  assert.equal(ui.calls.some(({ command }) => command.includes("claude")), false);
});

test("disconnecting Codex requires confirmation and does not call legacy provider controls", async () => {
  const ui = createUi();
  ui.handlers.set("disconnect_codex", () => {
    ui.backend.monitoring.setup = "disconnected";
    ui.backend.monitoring.enabled = false;
  });
  await ui.flush();
  ui.element("open-support").dispatch("click");
  await ui.flush();
  await ui.element("disconnect-codex").dispatch("click");
  assert.equal(ui.calls.some(({ command }) => command === "disconnect_codex"), false);
  await ui.element("disconnect-codex").dispatch("click");
  assert.equal(ui.calls.filter(({ command }) => command === "disconnect_codex").length, 1);
  assert.equal(ui.calls.some(({ command }) => command.includes("claude")), false);
  assert.equal(ui.element("monitoring-status").textContent, "Codex connection · Paused");
});

test("a saved pause with leftover hooks offers retry without implying monitoring will restart", async () => {
  const ui = createUi();
  ui.handlers.set("disconnect_codex", () => {
    Object.assign(ui.backend.monitoring, { enabled: false, setup: "disconnect_error" });
    throw new Error("private system error");
  });
  ui.handlers.set("retry_monitoring_setup", () => { throw new Error("still blocked"); });
  await ui.flush();
  ui.element("open-support").dispatch("click");
  await ui.flush();
  await ui.element("disconnect-codex").dispatch("click");
  await ui.element("disconnect-codex").dispatch("click");
  const feedback = ui.element("support-feedback");
  assert.match(feedback.textContent, /paused.*remove its hooks.*Retry disconnect/);
  assert.doesNotMatch(feedback.textContent, /wasn’t saved|turn back on|private/);
  assert.equal(ui.element("disconnect-codex").disabled, true);
  assert.equal(ui.element("repair-setup").textContent, "Retry disconnect");
  await ui.element("repair-setup").dispatch("click");
  assert.match(feedback.textContent, /remove its hooks.*Retry disconnect/);
  assert.equal(ui.calls.filter(({ command }) => command === "retry_monitoring_setup").length, 1);
});

test("if disconnect could not save the pause, keep the restart warning across Help visits", async () => {
  const ui = createUi();
  ui.handlers.set("disconnect_codex", () => {
    Object.assign(ui.backend.monitoring, { enabled: false, history: "write_pending" });
    throw new Error("private system error");
  });
  await ui.flush();
  ui.element("open-support").dispatch("click");
  await ui.flush();
  await ui.element("disconnect-codex").dispatch("click");
  await ui.element("disconnect-codex").dispatch("click");
  assert.match(ui.element("support-feedback").textContent, /Still connected.*pause wasn’t saved/);
  assert.equal(ui.element("monitoring-status").textContent, "Paused · Keep Breather open");
  ui.element("close-support").dispatch("click");
  ui.element("open-support").dispatch("click");
  await ui.flush();
  assert.match(ui.element("support-feedback").textContent, /monitoring may turn back on/);
});

test("disconnect from an existing pause does not invent a restart risk", async () => {
  const ui = createUi({ monitoring: { enabled: false } });
  ui.handlers.set("disconnect_codex", () => {
    ui.backend.monitoring.history = "write_pending";
    throw new Error("private system error");
  });
  await ui.flush();
  ui.element("open-support").dispatch("click");
  await ui.flush();
  await ui.element("disconnect-codex").dispatch("click");
  await ui.element("disconnect-codex").dispatch("click");
  assert.match(ui.element("support-feedback").textContent, /Monitoring is still off/);
  assert.doesNotMatch(ui.element("support-feedback").textContent, /wasn’t saved|turn back on|private/);
});

test("protected settings guide the user to Help instead of changing Codex hooks", async () => {
  const ui = createUi({ monitoring: { enabled: false, setup: "error", history: "protected" } });
  await ui.flush();
  await ui.element("start-monitoring").dispatch("click");
  await ui.flush();
  assert.equal(ui.element("support-view").hidden, false);
  assert.match(ui.element("support-feedback").textContent, /file access.*restart Breather/);
  assert.equal(ui.element("disconnect-codex").disabled, true);
  assert.equal(ui.element("repair-setup").disabled, true);
  assert.equal(ui.calls.some(({ command }) => command === "retry_monitoring_setup"), false);
  ui.backend.monitoring.history = "ready";
  await ui.call("refresh()");
  assert.doesNotMatch(ui.element("support-feedback").textContent, /restart Breather/);
  assert.equal(ui.element("disconnect-codex").disabled, false);
  assert.equal(ui.element("repair-setup").disabled, false);
});

test("Help only opens a fixed page by request, even without diagnostics or clipboard access", async () => {
  const ui = createUi({ monitoring: { app_version: "0.2.0+gh12900500123.1" } });
  await ui.flush();
  ui.element("open-support").dispatch("click");
  await ui.flush();
  assert.equal(ui.element("support-version").textContent, "v0.2.0+gh12900500123.1");
  await ui.element("open-feedback").dispatch("click");
  assert.equal(ui.element("copy-summary").disabled, true);
  const count = ui.calls.length;
  assert.ok(!ui.calls.some(c => c.command === "open_feedback_page"));
  ui.handlers.set("open_feedback_page", () => true);
  await ui.element("open-feedback-page").dispatch("click");
  assert.match(ui.element("copy-status").textContent, /Paste only/);
  assert.match(html, /GitHub issues are public/);
  ui.handlers.set("open_feedback_page", () => { throw Error("private"); });
  await ui.element("open-feedback-page").dispatch("click");
  assert.match(ui.element("copy-status").textContent, /github\.com\/zly1203\/Breather\/issues/);
  assert.equal(ui.calls.length, count + 2);
  assert.ok(ui.calls.slice(count).every(c => c.command === "open_feedback_page" && c.args === undefined));
});

function feedbackSnapshot() {
  return {
    application: { app_version: "0.2.0+gh12900500123.1", architecture: "aarch64" },
    current_run: { previous_run_unclean_detected: false },
    events: [],
    privacy: {
      contains_prompt_content: false,
      contains_file_or_project_paths: false,
      contains_claude_session_identifiers: false,
      contains_codex_session_identifiers: false,
      contains_raw_application_logs: false,
      uploaded_automatically: false,
    },
  };
}

test("Feedback only copies a reviewed build, architecture and unique approved issue codes", async () => {
  const ui = createUi();
  const snapshot = feedbackSnapshot();
  snapshot.current_run.previous_run_unclean_detected = true;
  const event = { app_version: snapshot.application.app_version, error_code: "hook_setup_failed", timestamp_utc_minute: "private" };
  snapshot.events.push(event, event, { ...event, error_code: "/private/path" },
    { ...event, app_version: "0.1.0", error_code: "process_panicked" });
  ui.handlers.set("get_diagnostics_snapshot", () => snapshot);
  ui.call("window.navigator = { clipboard: { writeText: async text => { window.copied = text; } } }");
  await ui.flush();
  ui.element("open-support").dispatch("click");
  await ui.flush();
  assert.ok(!ui.calls.some(call => call.command === "get_diagnostics_snapshot"));
  const count = ui.calls.length;
  await ui.element("open-feedback").dispatch("click");
  assert.equal(ui.call("window.copied"), undefined);
  assert.match(ui.element("feedback-note").textContent, /didn’t close normally/);
  const expected = "Breather 0.2.0+gh12900500123.1 · aarch64\nprevious_run_did_not_exit_cleanly\nhook_setup_failed";
  assert.equal(ui.element("feedback-summary").textContent, expected);
  await ui.element("copy-summary").dispatch("click");
  assert.equal(ui.call("window.copied"), expected);
  ui.call("window.navigator = {}");
  await ui.element("copy-summary").dispatch("click");
  assert.match(ui.element("copy-status").textContent, /Select and copy/);
  assert.deepEqual(ui.calls.slice(count).map(call => call.command), ["get_diagnostics_snapshot"]);
  ui.key("Escape");
  assert.equal(ui.element("support-view").hidden, false);
  assert.equal(ui.element("feedback-summary").textContent, "");
  snapshot.current_run.previous_run_unclean_detected = false;
  snapshot.events = [{ ...event, error_code: "previous_run_did_not_exit_cleanly" }];
  await ui.element("open-feedback").dispatch("click");
  assert.doesNotMatch(ui.element("feedback-note").textContent, /close normally/);
  assert.equal(ui.element("feedback-summary").textContent, "Breather 0.2.0+gh12900500123.1 · aarch64");
});

test("Feedback discards stale previews and refuses unexpected fields or an unsafe privacy contract", async () => {
  const ui = createUi();
  await ui.flush();
  ui.element("open-support").dispatch("click");
  await ui.flush();
  const pending = deferred();
  ui.handlers.set("get_diagnostics_snapshot", () => pending.promise);
  const loading = ui.element("open-feedback").dispatch("click");
  ui.element("close-feedback").dispatch("click");
  pending.resolve(feedbackSnapshot());
  await loading;
  assert.equal(ui.element("feedback-summary").textContent, "");
  for (const mutate of [
    s => { s.privacy.uploaded_automatically = true; },
    s => { s.application.architecture = "aarch64 /private/path"; },
    s => { s.application.app_version = "0.2.0+private"; },
  ]) {
    const snapshot = feedbackSnapshot();
    mutate(snapshot);
    ui.handlers.set("get_diagnostics_snapshot", () => snapshot);
    await ui.element("open-feedback").dispatch("click");
    assert.match(ui.element("feedback-summary").textContent, /unavailable/);
    assert.equal(ui.element("copy-summary").disabled, true);
    ui.element("close-feedback").dispatch("click");
  }
});

test("test notification waits for acceptance and handles a later refusal without leaking the error", async () => {
  const ui = createUi();
  await ui.flush();
  ui.element("open-support").dispatch("click");
  await ui.flush();
  const result = deferred();
  ui.handlers.set("test_notification", () => result.promise);
  const button = ui.element("test-notification");
  const feedback = ui.element("support-feedback");
  const pending = button.dispatch("click");
  await ui.flush();
  assert.equal(button.disabled, true);
  assert.equal(feedback.textContent, "Sending test…");
  result.resolve();
  await pending;
  assert.equal(button.disabled, false);
  assert.equal(button.textContent, "Send another test");
  assert.match(feedback.textContent, /Sent to macOS.*Focus/);
  ui.handlers.set("test_notification", () => { throw new Error("private system error"); });
  await button.dispatch("click");
  assert.equal(button.textContent, "Test notification");
  assert.equal(feedback.dataset.tone, "error");
  assert.match(feedback.textContent, /System Settings → Notifications → Breather/);
  assert.doesNotMatch(feedback.textContent, /private|Sent to macOS/);
});

test("Codex review instructions return when reopening Help and do not replace an action failure", async () => {
  const ui = createUi({ monitoring: { setup: "review_required", configured: false, enabled: false } });
  await ui.flush();
  ui.element("open-support").dispatch("click");
  await ui.flush();
  ui.handlers.set("test_notification", () => { throw new Error("unavailable"); });
  await ui.element("test-notification").dispatch("click");
  assert.match(ui.element("support-feedback").textContent, /Couldn’t send a test/);
  ui.element("close-support").dispatch("click");
  ui.element("open-support").dispatch("click");
  await ui.flush();
  assert.match(ui.element("support-feedback").textContent, /Settings → Hooks/);
});
