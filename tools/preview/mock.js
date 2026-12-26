// Loaded only by tools/preview.cjs. The shipped app never loads this file.
(() => {
  const scenario = new URLSearchParams(location.search).get("scenario") || "start";
  const firstRun = scenario === "start" || scenario === "review-required";
  const awaitingSignal = scenario === "review-required" || scenario === "waiting";
  const quiet = firstRun || scenario === "paused" || scenario === "error";
  let level = 50;
  let launchAtLogin = false;
  let total = firstRun ? 0 : 127;
  let session = firstRun ? null : {
    duration_minutes: scenario === "tired" ? 96 : 43,
    interaction_count: scenario === "tired" ? 49 : 17,
    character: scenario === "tired" ? "tired" : "fresh",
  };
  const status = {
    configured: !firstRun,
    enabled: !quiet,
    tracking: scenario === "active" || scenario === "tired",
    setup: scenario === "error" ? "error" : awaitingSignal ? "review_required" : "ready",
    provider: "codex",
    app_version: "0.2.0+preview",
    last_signal_at: firstRun || awaitingSignal ? null : Date.now(),
    history: "ready",
  };
  // Reset only this preview origin's onboarding hint, so selecting First Start
  // reliably returns to first use even after testing a completed start.
  try { localStorage.removeItem("breather-codex-onboarding-v1"); } catch {}
  const listeners = new Map();
  const notify = () => queueMicrotask(() => {
    for (const callback of listeners.get("monitoring-status-updated") || []) callback({});
    for (const callback of listeners.get("session-updated") || []) callback({});
  });
  const tell = (text) => parent.postMessage({ type: "breather-preview", text }, location.origin);
  // This preview-only button simulates the completed local Codex reply the
  // desktop app waits for. It does not open or send anything to Codex.
  window.addEventListener("message", (event) => {
    if (event.origin !== location.origin || event.source !== parent ||
        event.data?.type !== "breather-preview-signal" || status.setup !== "review_required") return;
    status.setup = "ready";
    status.last_signal_at = Date.now();
    tell(status.configured
      ? "已模拟本地 Codex 完成回复，已按上次选择恢复监测。不需要重新设置，也没有发送真实消息。"
      : "已模拟连接成功，监测仍然关闭。可以直接点 Start monitoring 开始，也可以先调整提醒频率。");
    notify();
  });
  window.__TAURI__ = {
    core: {
      invoke: async (command, args = {}) => {
        switch (command) {
          case "get_monitoring_status": return { ...status };
          case "get_session_stats": return session ? { ...session } : { active: false, character: "idle" };
          case "get_today_total": return total;
          case "get_intensity": return level;
          case "set_intensity":
            level = args.level;
            status.history = "ready";
            tell("灵敏度已在预览中保存；没有修改真实设置。");
            return;
          case "enable_monitoring":
            if (status.setup !== "ready") throw new Error("Codex setup incomplete");
            status.configured = true;
            status.enabled = true;
            status.history = "ready";
            tell("已模拟开始监测。你可以到 Help 中暂停，再调整灵敏度。");
            notify();
            return;
          case "disable_monitoring":
            status.enabled = false;
            status.tracking = false;
            if (scenario === "save-error") {
              status.history = "write_pending";
              notify();
              tell("这是演示，不是你的电脑正在报错。你已经暂停成功；只是电脑暂时记不住这次暂停，退出再打开 Breather 可能又会开始监测。先保持应用开启，它会自动重试。你的代码和对话没有受影响。");
              throw new Error("simulated persistence failure");
            }
            tell("已模拟暂停。现在调整提醒多少也不会重新开始监测；点击 Resume 才恢复。");
            notify();
            return;
          case "get_launch_at_login": return launchAtLogin;
          case "set_launch_at_login":
            launchAtLogin = args.enabled;
            tell("仅模拟开机启动开关，没有修改系统设置。");
            return;
          case "test_notification":
            tell("通知操作已模拟；浏览器预览不会发送 macOS 通知，原生通知仍需实机验证。");
            return;
          case "open_codex_project":
            tell("已模拟打开你选择的本地项目。真实应用会弹出文件夹选择框，再交给 Codex 打开；不会替你授权，也不会发送消息。这里没有打开真实应用。");
            return true;
          case "retry_monitoring_setup":
          case "reconnect_codex":
            status.setup = "review_required";
            status.last_signal_at = null;
            tell("已模拟安装 Codex 连接。下一步在 Codex 的 Settings → Hooks 只信任 Breather 的四项，再在本地任务发送消息并等回复结束。这只是预览，没有改动真实配置。");
            notify();
            return;
          case "disconnect_codex":
            status.setup = "disconnected";
            status.enabled = false;
            status.tracking = false;
            tell("已模拟断开；真实 Codex 和历史均未改变。");
            notify();
            return;
          case "clear_activity":
            session = null;
            total = 0;
            tell("仅清空本页模拟数据；重新选择场景即可恢复。");
            notify();
            return;
          case "open_feedback_page":
            tell("仅模拟反馈入口，不会打开 GitHub 或发送报告。");
            return false;
          case "get_diagnostics_snapshot":
            return {
              event_count: 12,
              application: { app_version: status.app_version, architecture: "aarch64" },
              current_run: { previous_run_unclean_detected: scenario === "error" },
              events: scenario === "error" ? [{ app_version: status.app_version, error_code: "hook_setup_failed" }] : [],
              privacy: {
                contains_prompt_content: false,
                contains_file_or_project_paths: false,
                contains_claude_session_identifiers: false,
                contains_codex_session_identifiers: false,
                contains_raw_application_logs: false,
                uploaded_automatically: false,
              },
            };
          case "choose_diagnostics_destination":
            tell("预览展示了诊断确认步骤；文件保存对话框需在原生 App 中检查。");
            return null;
          case "show_onboarding_window": return;
          default: throw new Error(`Preview does not simulate ${command}`);
        }
      },
    },
    event: {
      listen: async (name, callback) => {
        if (!listeners.has(name)) listeners.set(name, new Set());
        listeners.get(name).add(callback);
        return () => listeners.get(name)?.delete(callback);
      },
    },
  };
})();
