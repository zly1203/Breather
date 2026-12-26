"use strict";

const homeRepo = "zly1203/Breather";
const validRepo = value => /^[a-z0-9][a-z0-9-]{0,38}\/[a-z0-9_.-]{1,100}$/i.test(value) &&
  ![".", ".."].includes(value.split("/")[1]);

// Public, published release assets only. Missing counts must not appear as zero.
function releases(rows, breather) {
  if (!Array.isArray(rows)) throw Error("Invalid response");
  return rows.filter(r => !r.draft && !r.prerelease && r.published_at).flatMap(r => {
    const tag = r.tag_name;
    const match = /^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.exec(tag);
    const legacy = breather && !!match && +match[1] === 0 && +match[2] < 2;
    if (breather && !match) return [];
    const installers = r.assets.filter(a => {
      if (a.state !== "uploaded" || !(a.size > 0)) return false;
      if (!breather) return /\.(?:dmg|pkg|msi|exe|deb|appimage|apk)$/i.test(a.name);
      const prefix = "Breather_" + tag.slice(1) + "_universal";
      return legacy ? a.name === prefix + ".dmg" :
        a.name.startsWith(prefix) && /^_signed_gh\d+\.\d+\.dmg$/.test(a.name.slice(prefix.length));
    });
    if (!installers.length) return [];
    const count = installers.reduce((sum, a) => {
      if (!Number.isSafeInteger(a.download_count) || a.download_count < 0) throw Error("Unknown count");
      return sum + a.download_count;
    }, 0);
    return [{tag, legacy, count, published: Date.parse(r.published_at)}];
  }).sort((a, b) => b.published - a.published);
}

async function get(repo, path) {
  if (!validRepo(repo)) throw Error("Invalid repository");
  const response = await fetch("https://api.github.com/repos/" + repo + "/" + path, {
    signal: AbortSignal.timeout(12000), credentials: "omit", redirect: "error",
    referrerPolicy: "no-referrer", cache: "no-store"
  });
  if (!response.ok) throw Error("HTTP " + response.status);
  return response.json();
}

// Bound unauthenticated requests. Never present a partial total as complete.
async function list(repo, endpoint) {
  const all = [];
  for (let page = 1; page <= 3; page++) {
    const data = await get(repo, endpoint + "?per_page=100&page=" + page);
    if (!Array.isArray(data)) throw Error("Invalid list");
    all.push(...data);
    if (data.length < 100) return all;
  }
  throw Error("Too many results");
}

async function collect(repo) {
  const isHome = repo.toLowerCase() === homeRepo.toLowerCase();
  return Promise.allSettled([
    list(repo, "releases").then(rows => releases(rows, isHome)),
    list(repo, "issues").then(rows => rows.filter(row => !row.pull_request && row.state === "open").length),
    get(repo, isHome ? "actions/workflows/ci.yml/runs?per_page=1" : "actions/runs?per_page=1")
      .then(data => data.workflow_runs[0])
  ]);
}

if (typeof module !== "undefined") module.exports = { releases, validRepo, collect };
else mount();

function mount() {
  const $ = id => document.getElementById(id);
  const put = (id, value) => { $(id).textContent = value; };
  const input = $("repo");
  let active = homeRepo;
  let revision = 0;
  async function refresh(repo) {
    const request = ++revision;
    const breather = repo.toLowerCase() === homeRepo.toLowerCase();
    active = input.value = repo;
    $("refresh").disabled = true;
    $("check").classList.remove("error");
    $("website").hidden = !breather;
    document.title = "发布看板 · " + repo;
    put("name", breather ? "Breather" : repo);
    put("product", breather ? "Codex 版" : "最近发布");
    put("countLabel", breather ? "Codex 版下载次数" : "安装包下载次数");
    put("ci", breather ? "最近一次 CI 检查" : "最近一次自动检查");
    put("stamp", "正在更新…");
    for (const id of ["version", "count", "issues", "check", "history"]) put(id, "—");
    put("scope", breather ? "只统计正式 DMG，不含校验文件。下载次数不代表人数、安装量或活跃度。" :
      "统计正式版 DMG、PKG、MSI、EXE、DEB、AppImage 和 APK 下载次数，不含源码和测试版。");
    const base = "https://github.com/" + repo;
    for (const [id, path] of Object.entries({watch:"", releases:"/releases", inbox:"/issues",
      runs:"/actions", private:"/security/advisories"})) $(id).href = base + path;
    const results = await collect(repo);
    if (revision !== request) return;
    const [{value: rows}, {value: issues}, ci] = results;
    const error = "未获取";
    put("issues", issues ?? error);
    if (rows) {
      const current = rows.filter(row => !row.legacy);
      put("version", current[0]?.tag ?? (breather ? "未发布" : "暂无安装包"));
      put("count", current.length ? current.reduce((n,row) => n + row.count,0).toLocaleString() : "—");
      put("history", rows.length ? "" : "未找到符合条件的公开安装包");
      for (const row of rows) {
        const line = document.createElement("div");
        line.className = "row";
        const label = document.createElement("span");
        const total = document.createElement("strong");
        label.textContent = row.tag + (row.legacy ? "　旧版 · 不支持 Codex" : "");
        total.textContent = row.count.toLocaleString() + " 次";
        line.append(label,total);
        $("history").append(line);
      }
    } else {
      put("count", error);
      put("version", error);
      put("history", "未能读取版本列表，请直接查看发布记录。");
    }
    const run = ci.value;
    const status = {success:"通过", failure:"失败", cancelled:"已取消", timed_out:"超时", skipped:"已跳过"};
    if (run) {
      const state = run.status === "completed" ? status[run.conclusion] ?? "请查看记录" : "等待结果";
      put("check", [state, run.head_branch, "#" + run.run_number, run.created_at.slice(0,10)].join(" · "));
      $("check").classList.toggle("error", ["失败","超时"].includes(state));
      if (Number.isSafeInteger(run.id)) $("runs").href = base + "/actions/runs/" + run.id;
    } else put("check", ci.status === "rejected" ? error : "暂无检查记录");
    const failed = results.some(r => r.status === "rejected");
    $("stamp").classList.toggle("error",failed);
    put("stamp", new Date().toLocaleString("zh-CN") + (failed ?
      " · 部分数据不可用，请检查网络、仓库权限或稍后重试。" : " · 来自 GitHub 公开记录"));
    $("refresh").disabled = false;
  }
  for (const link of document.querySelectorAll("a")) { link.target = "_blank"; link.rel = "noopener noreferrer"; }
  $("refresh").onclick = () => refresh(active);
  input.form.onsubmit = event => {
    event.preventDefault();
    if (!validRepo(input.value.trim())) {
      put("hint", "请输入账号/仓库，例如 zly1203/Breather。");
      return;
    }
    input.form.closest("details").open = false;
    refresh(input.value.trim());
  };
  refresh(homeRepo);
}
