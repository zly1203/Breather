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
    "reconnect_claude",
    "get_launch_at_login",
    "set_launch_at_login",
    "test_notification",
    "clear_activity",
    "choose_diagnostics_destination",
    "get_diagnostics_snapshot",
    "export_diagnostics",
    "disconnect_claude",
  ];

  for (const command of expected) {
    assert.ok(app.includes(`"${command}"`), `UI never invokes ${command}`);
    assert.match(handlerBlock, new RegExp(`(?:controls::)?${command}\\b`));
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
  const previewIndex = exportHandler.indexOf('invoke("get_diagnostics_snapshot"');
  const destinationIndex = exportHandler.indexOf('invoke("choose_diagnostics_destination"');
  const exportIndex = exportHandler.indexOf('invoke("export_diagnostics"');
  assert.ok(previewIndex >= 0 && destinationIndex > previewIndex && exportIndex > destinationIndex);

  for (const field of [
    "contains_prompt_content",
    "contains_file_or_project_paths",
    "contains_claude_session_identifiers",
    "contains_raw_application_logs",
    "uploaded_automatically",
  ]) {
    assert.match(exportHandler, new RegExp(`${field}\\s*===\\s*false`));
  }
});

test("destructive support actions require a second click", () => {
  assert.match(app, /armDestructiveButton\(disconnectClaudeButton/);
  assert.match(app, /armDestructiveButton\(clearHistoryButton/);
  assert.match(app, /setTimeout\(resetDestructiveButtons,\s*6000\)/);
});

test("Reconnect and failed-disconnect recovery use distinct commands", () => {
  assert.match(
    app,
    /setup\s*===\s*"disconnected"\s*\?\s*"reconnect_claude"\s*:\s*"retry_monitoring_setup"/,
  );

  const startHandler = app.slice(app.indexOf('startMonitoringButton.addEventListener("click"'));
  assert.match(startHandler, /invoke\(setupRecoveryCommand\(setup\)\)/);

  const repairHandler = app.slice(app.indexOf('repairSetupButton.addEventListener("click"'));
  assert.match(repairHandler, /invoke\(setupRecoveryCommand\(setup\)\)/);
  assert.match(repairHandler, /setup\s*===\s*"disconnect_error"/);
});

test("Reconnect installs before clearing durable disconnect and never resumes", () => {
  const start = lib.indexOf("async fn reconnect_claude(");
  const end = lib.indexOf("async fn disconnect_claude(", start);
  assert.ok(start >= 0 && end > start, "missing isolated reconnect command");
  const command = lib.slice(start, end);

  const installIndex = command.indexOf("hook_install::ensure_hook_installed");
  const persistIndex = command.indexOf("set_claude_disconnected_and_save(false)");
  const readyIndex = command.lastIndexOf("HookSetupStatus::Ready");
  assert.ok(installIndex >= 0 && persistIndex > installIndex && readyIndex > persistIndex);
  assert.match(command, /lifecycle\.lock\(\)\.await/);
  assert.match(command, /ensure_claude_can_reconnect/);
  assert.match(command, /hook_install::disconnect_claude/);
  assert.doesNotMatch(command, /set_monitoring_enabled_and_save|monitoring_enabled\.store/);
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

test("a user can disconnect Claude before accepting monitoring", () => {
  const supportRefresh = app.slice(app.indexOf("function renderSupportStatus(status)"));
  const disconnectRule = supportRefresh.match(
    /disconnectClaudeButton\.disabled\s*=([\s\S]*?);/,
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

function createUi() {
  const elements = new Map();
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
    enable_monitoring: () => { backend.monitoring.enabled = true; },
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
      addEventListener() {},
    },
    localStorage: { getItem() { return null; }, setItem() {} },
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
  for (const setup of ["error", "disconnect_error", "claude_not_found"]) {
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
