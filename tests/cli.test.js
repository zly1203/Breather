const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn, spawnSync } = require("node:child_process");
const test = require("node:test");

const cliPath = path.join(__dirname, "..", "bin", "breather.js");
const cliModule = require(cliPath);

function makeFixture(t, settingsText, options = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "breather-cli-test-"));
  const homeDir = path.join(root, options.homeName || "home");
  const sourceHook = path.join(root, "source-hook.sh");
  const settingsPath = path.join(homeDir, ".claude", "settings.json");
  const hookPath = path.join(homeDir, ".breather", "hook.sh");
  const authTokenPath = path.join(homeDir, ".breather", "auth-token");

  fs.mkdirSync(homeDir, { recursive: true });
  fs.writeFileSync(sourceHook, "#!/bin/sh\nprintf 'new hook\\n'\n", { mode: 0o755 });
  if (settingsText !== undefined) {
    fs.mkdirSync(path.dirname(settingsPath), { recursive: true });
    fs.writeFileSync(settingsPath, settingsText);
  }

  t.after(() => fs.rmSync(root, { recursive: true, force: true }));

  return {
    root,
    homeDir,
    sourceHook,
    settingsPath,
    hookPath,
    authTokenPath,
    create(overrides = {}) {
      return cliModule.createCli({
        homeDir,
        sourceHook,
        log: () => {},
        error: () => {},
        moveNoClobber: testMoveNoClobber,
        ...overrides,
      });
    },
  };
}

function readJSON(filepath) {
  return JSON.parse(fs.readFileSync(filepath, "utf8"));
}

function backupFiles(settingsPath) {
  const prefix = `${path.basename(settingsPath)}.bak.`;
  return fs
    .readdirSync(path.dirname(settingsPath))
    .filter((name) => name.startsWith(prefix))
    .map((name) => path.join(path.dirname(settingsPath), name));
}

function allBreatherCommands(settings) {
  const commands = [];
  for (const [eventName, groups] of Object.entries(settings.hooks || {})) {
    if (!Array.isArray(groups)) continue;
    for (const group of groups) {
      if (!group || !Array.isArray(group.hooks)) continue;
      for (const handler of group.hooks) {
        const command = handler && handler.command;
        if (
          handler.type === "command" &&
          typeof command === "string" &&
          (command.includes("/.breather/hook.sh") || command.includes("/.vibe-break/hook.sh"))
        ) {
          commands.push({ eventName, command });
        }
      }
    }
  }
  return commands;
}

function quoteShell(value) {
  return `'${value.replaceAll("'", `'"'"'`)}'`;
}

function canonicalHandler(hookPath) {
  return { type: "command", command: quoteShell(hookPath), timeout: 1 };
}

function canonicalGroup(hookPath) {
  return { matcher: "", hooks: [canonicalHandler(hookPath)] };
}

function testMoveNoClobber(source, destination) {
  try {
    fs.lstatSync(destination);
    return false;
  } catch (error) {
    if (!error || error.code !== "ENOENT") throw error;
  }
  fs.renameSync(source, destination);
  return true;
}

async function waitForFile(filepath) {
  for (let attempt = 0; attempt < 500; attempt += 1) {
    if (fs.existsSync(filepath)) return;
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
  throw new Error(`timed out waiting for ${filepath}`);
}

test("the CLI module is importable without running a command", () => {
  const result = spawnSync(
    process.execPath,
    ["-e", `const cli = require(${JSON.stringify(cliPath)}); process.stdout.write(typeof cli.createCli);`],
    { encoding: "utf8" }
  );

  assert.equal(result.status, 0);
  assert.equal(result.stderr, "");
  assert.equal(result.stdout, "function");
});

test("init creates missing settings and installs one hook for send and Stop", (t) => {
  const fixture = makeFixture(t);

  fixture.create().init();

  const settings = readJSON(fixture.settingsPath);
  assert.deepEqual(Object.keys(settings.hooks), ["UserPromptSubmit", "Stop"]);
  assert.deepEqual(settings.hooks.UserPromptSubmit, [canonicalGroup(fixture.hookPath)]);
  assert.deepEqual(settings.hooks.Stop, [canonicalGroup(fixture.hookPath)]);
  assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), "#!/bin/sh\nprintf 'new hook\\n'\n");
  assert.equal(fs.statSync(fixture.hookPath).mode & 0o777, 0o755);
  assert.match(fs.readFileSync(fixture.authTokenPath, "utf8"), /^[0-9a-f]{64}\n$/);
  assert.equal(fs.statSync(fixture.authTokenPath).mode & 0o7777, 0o600);
  assert.deepEqual(backupFiles(fixture.settingsPath), []);
});

test("init keeps one private authentication token and never prints it", (t) => {
  const fixture = makeFixture(t);
  const messages = [];
  const firstSecret = Buffer.alloc(32, 0xa1);
  const secondSecret = Buffer.alloc(32, 0xb2);

  fixture.create({
    log: (message) => messages.push(message),
    randomBytes: () => firstSecret,
  }).init();
  const installed = fs.readFileSync(fixture.authTokenPath, "utf8");
  assert.equal(installed, `${"a1".repeat(32)}\n`);
  assert.equal(fs.statSync(fixture.authTokenPath).mode & 0o7777, 0o600);

  fixture.create({
    log: (message) => messages.push(message),
    randomBytes: () => secondSecret,
  }).init();
  assert.equal(fs.readFileSync(fixture.authTokenPath, "utf8"), installed);
  assert.doesNotMatch(messages.join("\n"), /a1a1a1|b2b2b2/);
});

test("init rejects unsafe authentication token files before changing hook settings", async (t) => {
  for (const kind of ["symlink", "directory", "permissive", "invalid"]) {
    await t.test(kind, (t) => {
      const originalSettings = '{"theme":"kept"}\n';
      const fixture = makeFixture(t, originalSettings);
      fs.mkdirSync(path.dirname(fixture.authTokenPath), { recursive: true });
      if (kind === "symlink") {
        const target = path.join(fixture.root, "outside-token");
        fs.writeFileSync(target, `${"c3".repeat(32)}\n`, { mode: 0o600 });
        fs.symlinkSync(target, fixture.authTokenPath);
      } else if (kind === "directory") {
        fs.mkdirSync(fixture.authTokenPath);
      } else {
        fs.writeFileSync(
          fixture.authTokenPath,
          kind === "invalid" ? "not-a-token\n" : `${"c3".repeat(32)}\n`,
          { mode: kind === "permissive" ? 0o644 : 0o600 }
        );
        fs.chmodSync(fixture.authTokenPath, kind === "permissive" ? 0o644 : 0o600);
      }

      assert.throws(() => fixture.create().init(), /authentication token/i);
      assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), originalSettings);
      assert.equal(fs.existsSync(fixture.hookPath), false);
    });
  }
});

test("status authenticates without exposing the token in user output", async (t) => {
  const fixture = makeFixture(t);
  const token = "d4".repeat(32);
  fs.mkdirSync(path.dirname(fixture.authTokenPath), { recursive: true });
  fs.writeFileSync(fixture.authTokenPath, `${token}\n`, { mode: 0o600 });
  fs.chmodSync(fixture.authTokenPath, 0o600);
  const messages = [];
  const calls = [];
  const sentAt = 1_700_000_000;
  const nonceBytes = Buffer.from("00112233445566778899aabbccddeeff", "hex");
  const nonce = nonceBytes.toString("hex");
  const authBody = `{"v":1,"sent_at":${sentAt},"nonce":"${nonce}"}`;
  const signature = crypto
    .createHmac("sha256", Buffer.from(token, "hex"))
    .update(Buffer.concat([
      Buffer.from("breather-http-auth-v1\0GET\0/status\0", "utf8"),
      Buffer.from(authBody, "utf8"),
    ]))
    .digest("hex");

  await fixture.create({
    log: (message) => messages.push(message),
    now: () => sentAt * 1000 + 987,
    randomBytes: () => nonceBytes,
    fetch: async (url, options) => {
      calls.push({ url, options });
      return { ok: true, json: async () => ({ active: false }) };
    },
  }).status();

  assert.equal(calls.length, 1);
  assert.equal(calls[0].url, "http://127.0.0.1:17422/status");
  assert.deepEqual(calls[0].options, {
    headers: {
      "X-Breather-Auth-Version": "1",
      "X-Breather-Sent-At": String(sentAt),
      "X-Breather-Nonce": nonce,
      "X-Breather-Signature": signature,
    },
  });
  assert.match(messages.join("\n"), /App is running\. No active session/);
  assert.doesNotMatch(messages.join("\n"), new RegExp(token));
  assert.doesNotMatch(JSON.stringify(calls), new RegExp(token));
  assert.doesNotMatch(JSON.stringify(calls), /X-Breather-Token/i);
});

test("status does not send an unauthenticated request when the token is unavailable", async (t) => {
  const fixture = makeFixture(t);
  const messages = [];
  let called = false;

  await fixture.create({
    log: (message) => messages.push(message),
    fetch: async () => {
      called = true;
      throw new Error("must not be called");
    },
  }).status();

  assert.equal(called, false);
  assert.match(messages.join("\n"), /App is not running/);
});

test("init rejects malformed settings before changing settings or the installed hook", async (t) => {
  const cases = [
    ["invalid JSON", "{ definitely not json", /valid JSON/i],
    ["non-object root", "[]\n", /top level.*object/i],
    ["non-object hooks", '{"hooks":[]}\n', /hooks.*object/i],
    ["non-array Stop", '{"hooks":{"Stop":{}}}\n', /hooks\.Stop.*array/i],
    ["non-array other event", '{"hooks":{"PostToolUse":{}}}\n', /hooks\.PostToolUse.*array/i],
    [
      "invalid hook group",
      '{"hooks":{"PostToolUse":[{"matcher":""}]}}\n',
      /invalid hook group/i,
    ],
  ];

  for (const [name, originalSettings, expectedError] of cases) {
    await t.test(name, (t) => {
      const fixture = makeFixture(t, originalSettings);
      fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
      fs.writeFileSync(fixture.hookPath, "existing installed hook\n");

      assert.throws(() => fixture.create().init(), expectedError);
      assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), originalSettings);
      assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), "existing installed hook\n");
      assert.deepEqual(backupFiles(fixture.settingsPath), []);
    });
  }
});

test("init rejects non-UTF-8 settings without changing settings or the installed hook", (t) => {
  const originalSettings = Buffer.concat([
    Buffer.from('{"theme":"', "utf8"),
    Buffer.from([0x80]),
    Buffer.from('"}\n', "utf8"),
  ]);
  const fixture = makeFixture(t, originalSettings);
  fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
  fs.writeFileSync(fixture.hookPath, "existing installed hook\n");

  assert.throws(() => fixture.create().init(), /UTF-8/i);
  assert.deepEqual(fs.readFileSync(fixture.settingsPath), originalSettings);
  assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), "existing installed hook\n");
  assert.deepEqual(backupFiles(fixture.settingsPath), []);
});

test("init rejects a settings symlink without changing the link, target, or installed hook", (t) => {
  const fixture = makeFixture(t);
  const targetPath = path.join(fixture.root, "actual-settings.json");
  const originalTarget = '{"theme":"target"}\n';
  fs.mkdirSync(path.dirname(fixture.settingsPath), { recursive: true });
  fs.writeFileSync(targetPath, originalTarget);
  fs.symlinkSync(targetPath, fixture.settingsPath);
  fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
  fs.writeFileSync(fixture.hookPath, "existing installed hook\n");

  assert.throws(() => fixture.create().init(), /symbolic link/i);
  assert.equal(fs.lstatSync(fixture.settingsPath).isSymbolicLink(), true);
  assert.equal(fs.readlinkSync(fixture.settingsPath), targetPath);
  assert.equal(fs.readFileSync(targetPath, "utf8"), originalTarget);
  assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), "existing installed hook\n");
  assert.deepEqual(backupFiles(fixture.settingsPath), []);
});

test("init and uninstall reject non-regular settings before reading or touching the hook", async (t) => {
  for (const action of ["init", "uninstall"]) {
    for (const kind of ["directory", "fifo"]) {
      await t.test(`${action}: ${kind}`, (t) => {
        const fixture = makeFixture(t);
        fs.mkdirSync(path.dirname(fixture.settingsPath), { recursive: true });
        if (kind === "directory") fs.mkdirSync(fixture.settingsPath);
        else {
          const result = spawnSync("mkfifo", [fixture.settingsPath], { encoding: "utf8" });
          assert.equal(result.status, 0, result.stderr);
        }
        fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
        fs.copyFileSync(fixture.sourceHook, fixture.hookPath);

        const fakeFs = Object.create(fs);
        fakeFs.readFileSync = (filepath, ...args) => {
          if (path.resolve(filepath) === path.resolve(fixture.settingsPath)) {
            throw new Error("settings read must not be attempted");
          }
          return fs.readFileSync(filepath, ...args);
        };

        assert.throws(() => fixture.create({ fs: fakeFs })[action](), /not a regular file/i);
        assert.equal(fs.lstatSync(fixture.settingsPath)[kind === "fifo" ? "isFIFO" : "isDirectory"](), true);
        assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), fs.readFileSync(fixture.sourceHook, "utf8"));
      });
    }
  }
});

test("a settings read error is not treated as a missing file", (t) => {
  const originalSettings = '{"theme":"kept"}\n';
  const fixture = makeFixture(t, originalSettings);
  fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
  fs.writeFileSync(fixture.hookPath, "existing installed hook\n");

  const fakeFs = Object.create(fs);
  fakeFs.readFileSync = (filepath, ...args) => {
    if (path.resolve(filepath) === path.resolve(fixture.settingsPath)) {
      const err = new Error("permission denied by test");
      err.code = "EACCES";
      throw err;
    }
    return fs.readFileSync(filepath, ...args);
  };

  assert.throws(() => fixture.create({ fs: fakeFs }).init(), /read.*settings\.json.*permission denied/i);
  assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), originalSettings);
  assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), "existing installed hook\n");
});

test("init makes a byte-for-byte backup before changing settings and aborts if backup fails", async (t) => {
  const originalSettings = '{\n  "theme": "kept"\n}\n';

  await t.test("successful backup", (t) => {
    const fixture = makeFixture(t, originalSettings);
    fixture.create().init();

    const backups = backupFiles(fixture.settingsPath);
    assert.equal(backups.length, 1);
    assert.equal(fs.readFileSync(backups[0], "utf8"), originalSettings);
  });

  await t.test("failed backup promotion preserves the recovery file", (t) => {
    const fixture = makeFixture(t, originalSettings);
    fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
    fs.copyFileSync(fixture.sourceHook, fixture.hookPath);
    const moveNoClobber = (source, destination) => {
      if (path.basename(destination).includes(".bak.")) {
        const err = new Error("simulated backup promotion failure");
        err.code = "EIO";
        throw err;
      }
      return testMoveNoClobber(source, destination);
    };

    assert.throws(() => fixture.create({ moveNoClobber }).init(), /backup promotion failure/i);
    assert.equal(readJSON(fixture.settingsPath).theme, "kept");
    const recovery = fs.readdirSync(path.dirname(fixture.settingsPath)).find((name) =>
      name.startsWith(`${path.basename(fixture.settingsPath)}.recovery-`)
    );
    assert.ok(recovery);
    assert.equal(
      fs.readFileSync(path.join(path.dirname(fixture.settingsPath), recovery), "utf8"),
      originalSettings
    );
    assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), fs.readFileSync(fixture.sourceHook, "utf8"));
  });

  await t.test("moved-aside verification compares raw bytes", (t) => {
    const fixture = makeFixture(t, originalSettings);
    fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
    fs.copyFileSync(fixture.sourceHook, fixture.hookPath);
    const fakeFs = Object.create(fs);
    fakeFs.readFileSync = (filepath, encoding) => {
      if (
        path.basename(filepath).startsWith(`${path.basename(fixture.settingsPath)}.recovery-`) &&
        encoding === undefined
      ) {
        return Buffer.from("different backup bytes\n");
      }
      return fs.readFileSync(filepath, encoding);
    };

    assert.throws(() => fixture.create({ fs: fakeFs }).init(), /changed while it was being moved aside/i);
    assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), originalSettings);
    assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), fs.readFileSync(fixture.sourceHook, "utf8"));
  });
});

test("a failed no-clobber settings recovery link leaves the original settings intact", (t) => {
  const originalSettings = '{"theme":"kept"}\n';
  const fixture = makeFixture(t, originalSettings);
  const moveNoClobber = (source, destination) => {
    if (
      path.resolve(source) === path.resolve(fixture.settingsPath) &&
      path.basename(destination).includes(".recovery-")
    ) {
      const err = new Error("simulated rename failure");
      err.code = "EIO";
      throw err;
    }
    return testMoveNoClobber(source, destination);
  };

  assert.throws(
    () => fixture.create({ moveNoClobber }).init(),
    /atomically write.*simulated rename failure/i
  );
  assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), originalSettings);
  assert.equal(
    fs.readdirSync(path.dirname(fixture.settingsPath)).some((name) => name.includes(".tmp-")),
    false
  );
});

test("init aborts instead of overwriting settings changed by another process", async (t) => {
  await t.test("different bytes", (t) => {
    const originalSettings = '{"theme":"initial"}\n';
    const concurrentSettings = '{"theme":"concurrent"}\n';
    const fixture = makeFixture(t, originalSettings);
    fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
    fs.copyFileSync(fixture.sourceHook, fixture.hookPath);
    const fakeFs = Object.create(fs);
    let injected = false;
    let settingsReads = 0;
    fakeFs.readFileSync = (filepath, ...args) => {
      if (path.resolve(filepath) === path.resolve(fixture.settingsPath)) {
        settingsReads += 1;
      }
      if (!injected && settingsReads === 2) {
        injected = true;
        fs.writeFileSync(fixture.settingsPath, concurrentSettings);
      }
      return fs.readFileSync(filepath, ...args);
    };

    assert.throws(() => fixture.create({ fs: fakeFs }).init(), /settings.*changed/i);
    assert.equal(injected, true);
    assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), concurrentSettings);
    assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), fs.readFileSync(fixture.sourceHook, "utf8"));
  });

  await t.test("same bytes but changed permissions", (t) => {
    const originalSettings = '{"theme":"initial"}\n';
    const fixture = makeFixture(t, originalSettings);
    fs.chmodSync(fixture.settingsPath, 0o640);
    fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
    fs.copyFileSync(fixture.sourceHook, fixture.hookPath);
    const fakeFs = Object.create(fs);
    let settingsInspections = 0;
    fakeFs.lstatSync = (filepath, ...args) => {
      if (path.resolve(filepath) === path.resolve(fixture.settingsPath)) {
        settingsInspections += 1;
        if (settingsInspections === 2) fs.chmodSync(fixture.settingsPath, 0o600);
      }
      return fs.lstatSync(filepath, ...args);
    };

    assert.throws(() => fixture.create({ fs: fakeFs }).init(), /settings.*changed/i);
    assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), originalSettings);
    assert.equal(fs.statSync(fixture.settingsPath).mode & 0o777, 0o600);
    assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), fs.readFileSync(fixture.sourceHook, "utf8"));
  });

  await t.test("same bytes but atomically replaced file", (t) => {
    const originalSettings = '{"theme":"initial"}\n';
    const fixture = makeFixture(t, originalSettings);
    fs.chmodSync(fixture.settingsPath, 0o640);
    fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
    fs.copyFileSync(fixture.sourceHook, fixture.hookPath);
    const originalInode = fs.lstatSync(fixture.settingsPath).ino;
    const fakeFs = Object.create(fs);
    let settingsInspections = 0;
    fakeFs.lstatSync = (filepath, ...args) => {
      if (path.resolve(filepath) === path.resolve(fixture.settingsPath)) {
        settingsInspections += 1;
        if (settingsInspections === 2) {
          const replacement = path.join(path.dirname(fixture.settingsPath), "replacement.json");
          fs.writeFileSync(replacement, originalSettings, { mode: 0o640 });
          fs.renameSync(replacement, fixture.settingsPath);
        }
      }
      return fs.lstatSync(filepath, ...args);
    };

    assert.throws(() => fixture.create({ fs: fakeFs }).init(), /settings.*changed/i);
    assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), originalSettings);
    assert.notEqual(fs.lstatSync(fixture.settingsPath).ino, originalInode);
    assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), fs.readFileSync(fixture.sourceHook, "utf8"));
  });
});

test("init preserves every supported handler type", (t) => {
  const fixture = makeFixture(t);
  const validHandlers = [
    { type: "command", command: "/opt/third-party/hook.sh" },
    { type: "http", url: "https://example.test/hook" },
    { type: "prompt", prompt: "keep this prompt" },
    { type: "agent", prompt: "keep this agent prompt" },
    { type: "mcp_tool", server: "example-server", tool: "example-tool" },
  ];
  const initial = {
    hooks: {
      PostToolUse: [{ matcher: "", hooks: validHandlers }],
    },
  };
  fs.mkdirSync(path.dirname(fixture.settingsPath), { recursive: true });
  fs.writeFileSync(fixture.settingsPath, `${JSON.stringify(initial, null, 2)}\n`);

  fixture.create().init();

  const settings = readJSON(fixture.settingsPath);
  assert.deepEqual(settings.hooks.PostToolUse, [
    { matcher: "", hooks: validHandlers },
  ]);
  assert.deepEqual(allBreatherCommands(settings), [
    { eventName: "UserPromptSubmit", command: quoteShell(fixture.hookPath) },
    { eventName: "Stop", command: quoteShell(fixture.hookPath) },
  ]);
});

test("init rejects malformed or unknown handler types before changing files", async (t) => {
  const invalidHandlers = [
    ["missing type", { command: "/opt/tool" }],
    ["empty type", { type: "   ", command: "/opt/tool" }],
    ["unknown type", { type: "custom", command: "/opt/tool" }],
    ["command without command", { type: "command" }],
    ["command with empty command", { type: "command", command: "  " }],
    ["http without url", { type: "http" }],
    ["prompt without prompt", { type: "prompt" }],
    ["agent without prompt", { type: "agent", prompt: "" }],
    ["mcp tool without server", { type: "mcp_tool", tool: "tool" }],
    ["mcp tool without tool", { type: "mcp_tool", server: "server" }],
  ];

  for (const [name, handler] of invalidHandlers) {
    await t.test(name, (t) => {
      const originalSettings = `${JSON.stringify({
        hooks: { PostToolUse: [{ matcher: "", hooks: [handler] }] },
      })}\n`;
      const fixture = makeFixture(t, originalSettings);
      fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
      fs.writeFileSync(fixture.hookPath, "existing installed hook\n");

      assert.throws(() => fixture.create().init(), /invalid hook handler/i);
      assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), originalSettings);
      assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), "existing installed hook\n");
      assert.deepEqual(backupFiles(fixture.settingsPath), []);
    });
  }
});

test("init preserves third-party arguments and rejects compound Breather commands", (t) => {
  const fixture = makeFixture(t);
  const thirdParty = {
    type: "command",
    command: "/opt/third-party --backup=/Users/alice/.breather/hook.sh",
  };
  const environmentAssignment = {
    type: "command",
    command: "BACKUP=/Users/alice/.breather/hook.sh /opt/third-party",
  };
  const initial = {
    hooks: {
      PostToolUse: [
        { matcher: "", hooks: [thirdParty, environmentAssignment] },
      ],
    },
  };
  fs.mkdirSync(path.dirname(fixture.settingsPath), { recursive: true });
  fs.writeFileSync(fixture.settingsPath, `${JSON.stringify(initial, null, 2)}\n`);

  fixture.create().init();

  const settings = readJSON(fixture.settingsPath);
  assert.deepEqual(settings.hooks.PostToolUse[0].hooks, [
    thirdParty,
    environmentAssignment,
  ]);

  const compound = {
    hooks: {
      PostToolUse: [
        {
          matcher: "",
          hooks: [
            {
              type: "command",
              command: `${fixture.hookPath} && /opt/third-party`,
            },
          ],
        },
      ],
    },
  };
  fs.writeFileSync(fixture.settingsPath, `${JSON.stringify(compound, null, 2)}\n`);
  assert.throws(() => fixture.create().init(), /compound Breather hook/i);
});

test("init and uninstall reject ambiguous Breather shell commands without changing files", async (t) => {
  for (const action of ["init", "uninstall"]) {
    for (const suffix of [
      "\n/opt/third-party",
      "\r/opt/third-party",
      " `run-third-party`",
      " $(run-third-party)",
    ]) {
      const fixture = makeFixture(t);
      const command = `${fixture.hookPath}${suffix}`;
      await t.test(`${action}: ${JSON.stringify(command)}`, (t) => {
        const originalSettings = `${JSON.stringify({
          hooks: {
            Stop: [{ matcher: "", hooks: [{ type: "command", command }] }],
          },
        })}\n`;
        fs.mkdirSync(path.dirname(fixture.settingsPath), { recursive: true });
        fs.writeFileSync(fixture.settingsPath, originalSettings);
        fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
        fs.writeFileSync(fixture.hookPath, "existing installed hook\n");

        assert.throws(() => fixture.create()[action](), /compound Breather hook/i);
        assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), originalSettings);
        assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), "existing installed hook\n");
        assert.deepEqual(backupFiles(fixture.settingsPath), []);
      });
    }
  }
});

test("legacy unquoted hook paths under a home with spaces migrate and uninstall safely", (t) => {
  const fixture = makeFixture(t, undefined, { homeName: "Person With Spaces" });
  const legacyHookPath = path.join(fixture.homeDir, ".vibe-break", "hook.sh");
  const thirdParty = {
    type: "command",
    command: `/opt/third-party --backup=${fixture.hookPath}`,
  };
  const initial = {
    hooks: {
      PostToolUse: [
        {
          matcher: "",
          hooks: [
            { type: "command", command: `${fixture.hookPath} --legacy` },
            { type: "command", command: legacyHookPath },
            thirdParty,
          ],
        },
      ],
    },
  };
  fs.mkdirSync(path.dirname(fixture.settingsPath), { recursive: true });
  fs.writeFileSync(fixture.settingsPath, `${JSON.stringify(initial, null, 2)}\n`);

  fixture.create().init();

  const migrated = readJSON(fixture.settingsPath);
  assert.deepEqual(migrated.hooks.PostToolUse, [{ matcher: "", hooks: [thirdParty] }]);
  assert.deepEqual(migrated.hooks.UserPromptSubmit, [canonicalGroup(fixture.hookPath)]);
  assert.deepEqual(migrated.hooks.Stop, [canonicalGroup(fixture.hookPath)]);

  fs.writeFileSync(fixture.settingsPath, `${JSON.stringify(initial, null, 2)}\n`);
  fixture.create().uninstall();

  const uninstalled = readJSON(fixture.settingsPath);
  assert.deepEqual(uninstalled.hooks.PostToolUse, [{ matcher: "", hooks: [thirdParty] }]);
  assert.equal(fs.existsSync(fixture.hookPath), false);
});

test("init normalizes Breather handlers across events without losing siblings or group fields", (t) => {
  const fixture = makeFixture(t);
  const oldHook = path.join(fixture.homeDir, ".vibe-break", "hook.sh");
  const otherOldHook = `${path.join(fixture.homeDir, ".vibe-break", "hook.sh")} --legacy`;
  const thirdPost = { type: "command", command: "/opt/post-tool/hook.sh" };
  const thirdStop = { type: "command", command: "/opt/stop-tool/hook.sh" };
  const thirdOther = { type: "prompt", prompt: "keep this" };
  const initial = {
    theme: "kept",
    hooks: {
      PostToolUse: [
        {
          matcher: "Write",
          label: "post group fields stay",
          hooks: [thirdPost, { type: "command", command: oldHook }],
        },
        {
          matcher: "old only",
          hooks: [{ type: "command", command: fixture.hookPath }],
        },
      ],
      Stop: [
        {
          matcher: "conversation",
          label: "chosen group fields stay",
          hooks: [
            thirdStop,
            { type: "command", command: oldHook, timeout: 2 },
            { type: "command", command: fixture.hookPath },
            thirdOther,
          ],
        },
        {
          matcher: "duplicate only",
          hooks: [{ type: "command", command: fixture.hookPath }],
        },
      ],
      Notification: [
        {
          matcher: "notice",
          custom: { keep: true },
          hooks: [{ type: "command", command: otherOldHook }, thirdOther],
        },
      ],
      UserPromptSubmit: [
        {
          matcher: "prompt",
          label: "prompt group fields stay",
          hooks: [thirdPost, { type: "command", command: fixture.hookPath }],
        },
        {
          matcher: "duplicate prompt",
          hooks: [{ type: "command", command: oldHook }],
        },
      ],
    },
  };
  const originalSettings = `${JSON.stringify(initial, null, 2)}\n`;
  fs.mkdirSync(path.dirname(fixture.settingsPath), { recursive: true });
  fs.writeFileSync(fixture.settingsPath, originalSettings);

  fixture.create().init();

  const settings = readJSON(fixture.settingsPath);
  assert.equal(settings.theme, "kept");
  assert.deepEqual(settings.hooks.PostToolUse, [
    {
      matcher: "Write",
      label: "post group fields stay",
      hooks: [thirdPost],
    },
  ]);
  assert.equal(settings.hooks.Stop.length, 2);
  assert.equal(settings.hooks.Stop[0].matcher, "conversation");
  assert.equal(settings.hooks.Stop[0].label, "chosen group fields stay");
  assert.deepEqual(settings.hooks.Stop[0].hooks, [thirdStop, thirdOther]);
  assert.deepEqual(settings.hooks.Stop[1].hooks, [
    canonicalHandler(fixture.hookPath),
  ]);
  assert.equal(settings.hooks.UserPromptSubmit.length, 2);
  assert.equal(settings.hooks.UserPromptSubmit[0].label, "prompt group fields stay");
  assert.deepEqual(settings.hooks.UserPromptSubmit[0].hooks, [thirdPost]);
  assert.deepEqual(settings.hooks.UserPromptSubmit[1], canonicalGroup(fixture.hookPath));
  assert.deepEqual(settings.hooks.Notification, [
    {
      matcher: "notice",
      custom: { keep: true },
      hooks: [thirdOther],
    },
  ]);
  assert.deepEqual(allBreatherCommands(settings), [
    { eventName: "Stop", command: quoteShell(fixture.hookPath) },
    { eventName: "UserPromptSubmit", command: quoteShell(fixture.hookPath) },
  ]);

  const settingsAfterFirstInit = fs.readFileSync(fixture.settingsPath, "utf8");
  const backupsAfterFirstInit = backupFiles(fixture.settingsPath);
  fixture.create().init();
  assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), settingsAfterFirstInit);
  assert.deepEqual(backupFiles(fixture.settingsPath), backupsAfterFirstInit);
});

test("uninstall removes only matching handlers and preserves Breather data", (t) => {
  const fixture = makeFixture(t);
  const thirdStop = { type: "command", command: "/opt/third-party/hook.sh" };
  const similarlyNamedThirdParty = {
    type: "command",
    command: "/opt/tools/breather/hook.sh",
  };
  const initial = {
    untouched: true,
    hooks: {
      Stop: [
        {
          matcher: "mixed",
          label: "preserve me",
          hooks: [
            { type: "command", command: fixture.hookPath },
            thirdStop,
            similarlyNamedThirdParty,
          ],
        },
        {
          matcher: "only Breather",
          hooks: [{ type: "command", command: path.join(fixture.homeDir, ".vibe-break", "hook.sh") }],
        },
      ],
      PostToolUse: [
        {
          matcher: "legacy mixed",
          custom: 42,
          hooks: [
            { type: "command", command: `${fixture.hookPath} --old` },
            { type: "prompt", prompt: "third party" },
          ],
        },
      ],
      UserPromptSubmit: [
        {
          matcher: "submit mixed",
          custom: "keep submit",
          hooks: [
            { type: "command", command: fixture.hookPath },
            { type: "http", url: "https://example.test/submit" },
          ],
        },
      ],
    },
  };
  const originalSettings = `${JSON.stringify(initial, null, 2)}\n`;
  fs.mkdirSync(path.dirname(fixture.settingsPath), { recursive: true });
  fs.writeFileSync(fixture.settingsPath, originalSettings);
  fs.mkdirSync(path.join(fixture.homeDir, ".breather", "history"), { recursive: true });
  fs.copyFileSync(fixture.sourceHook, fixture.hookPath);
  fs.writeFileSync(path.join(fixture.homeDir, ".breather", "state.json"), "{}\n");
  fs.writeFileSync(path.join(fixture.homeDir, ".breather", "history", "day.json"), "{}\n");

  fixture.create().uninstall();

  const settings = readJSON(fixture.settingsPath);
  assert.equal(settings.untouched, true);
  assert.deepEqual(settings.hooks.Stop, [
    {
      matcher: "mixed",
      label: "preserve me",
      hooks: [thirdStop, similarlyNamedThirdParty],
    },
  ]);
  assert.deepEqual(settings.hooks.PostToolUse, [
    {
      matcher: "legacy mixed",
      custom: 42,
      hooks: [{ type: "prompt", prompt: "third party" }],
    },
  ]);
  assert.deepEqual(settings.hooks.UserPromptSubmit, [
    {
      matcher: "submit mixed",
      custom: "keep submit",
      hooks: [{ type: "http", url: "https://example.test/submit" }],
    },
  ]);
  assert.deepEqual(allBreatherCommands(settings), []);
  assert.equal(fs.existsSync(fixture.hookPath), false);
  assert.equal(fs.readFileSync(path.join(fixture.homeDir, ".breather", "state.json"), "utf8"), "{}\n");
  assert.equal(
    fs.readFileSync(path.join(fixture.homeDir, ".breather", "history", "day.json"), "utf8"),
    "{}\n"
  );
  assert.equal(fs.existsSync(path.join(fixture.homeDir, ".breather")), true);
  const backups = backupFiles(fixture.settingsPath);
  assert.equal(backups.length, 1);
  assert.equal(fs.readFileSync(backups[0], "utf8"), originalSettings);
});

test("uninstall removes the active hook but preserves its recovery directory", (t) => {
  const fixture = makeFixture(t);
  fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
  fs.copyFileSync(fixture.sourceHook, fixture.hookPath);

  fixture.create().uninstall();

  assert.equal(fs.existsSync(path.join(fixture.homeDir, ".breather")), true);
  assert.equal(fs.existsSync(fixture.hookPath), false);
  assert.equal(
    fs.readdirSync(path.dirname(fixture.hookPath)).some((name) => name.startsWith("hook.sh.recovery-")),
    true
  );
  assert.equal(fs.existsSync(fixture.settingsPath), false);
});

test("uninstall validates and backs up settings before deleting hook.sh", async (t) => {
  await t.test("invalid settings", (t) => {
    const originalSettings = "not json\n";
    const fixture = makeFixture(t, originalSettings);
    fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
    fs.writeFileSync(fixture.hookPath, "installed hook\n");

    assert.throws(() => fixture.create().uninstall(), /valid JSON/i);
    assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), originalSettings);
    assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), "installed hook\n");
  });

  await t.test("failed backup", (t) => {
    const fixture = makeFixture(t);
    const originalSettings = JSON.stringify({
      hooks: {
        Stop: [
          {
            matcher: "",
            hooks: [{ type: "command", command: fixture.hookPath }],
          },
        ],
      },
    });
    fs.mkdirSync(path.dirname(fixture.settingsPath), { recursive: true });
    fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
    fs.writeFileSync(fixture.settingsPath, originalSettings);
    fs.copyFileSync(fixture.sourceHook, fixture.hookPath);
    const moveNoClobber = (source, destination) => {
      if (path.basename(destination).includes(".bak.")) {
        throw new Error("simulated backup failure");
      }
      return testMoveNoClobber(source, destination);
    };

    assert.throws(() => fixture.create({ moveNoClobber }).uninstall(), /simulated backup failure/i);
    assert.deepEqual(readJSON(fixture.settingsPath), {});
    const recovery = fs.readdirSync(path.dirname(fixture.settingsPath)).find((name) =>
      name.startsWith(`${path.basename(fixture.settingsPath)}.recovery-`)
    );
    assert.ok(recovery);
    assert.equal(
      fs.readFileSync(path.join(path.dirname(fixture.settingsPath), recovery), "utf8"),
      originalSettings
    );
    assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), fs.readFileSync(fixture.sourceHook, "utf8"));
  });
});

test("init and uninstall reject a symlinked or non-directory Breather directory", async (t) => {
  for (const action of ["init", "uninstall"]) {
    for (const kind of ["symlink", "file"]) {
      await t.test(`${action}: ${kind}`, (t) => {
        const fixture = makeFixture(t, '{"theme":"unchanged"}\n');
        const breatherDir = path.dirname(fixture.hookPath);
        const externalDir = path.join(fixture.root, "external-third-party");
        const externalHook = path.join(externalDir, "hook.sh");
        fs.mkdirSync(externalDir);
        fs.writeFileSync(externalHook, "THIRD PARTY CONTENT\n");
        if (kind === "symlink") fs.symlinkSync(externalDir, breatherDir);
        else fs.writeFileSync(breatherDir, "not a directory\n");

        assert.throws(() => fixture.create()[action](), /must be a real directory/i);
        assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), '{"theme":"unchanged"}\n');
        assert.equal(fs.readFileSync(externalHook, "utf8"), "THIRD PARTY CONTENT\n");
      });
    }
  }
});

test("a Breather directory identity change is rejected before changing settings", (t) => {
  const fixture = makeFixture(t, '{"theme":"initial"}\n');
  const breatherDir = path.dirname(fixture.hookPath);
  const movedDir = path.join(fixture.root, "original-breather-dir");
  const externalDir = path.join(fixture.root, "external-third-party");
  const externalHook = path.join(externalDir, "hook.sh");
  fs.mkdirSync(breatherDir, { recursive: true });
  fs.copyFileSync(path.join(__dirname, "..", "hook", "hook.legacy.sh"), fixture.hookPath);
  fs.mkdirSync(externalDir);
  fs.writeFileSync(externalHook, "THIRD PARTY CONTENT\n");
  let swapped = false;
  const moveNoClobber = (source, destination) => {
    const result = testMoveNoClobber(source, destination);
    if (!swapped && path.basename(destination).startsWith("hook.sh.recovery-")) {
      swapped = true;
      fs.renameSync(breatherDir, movedDir);
      fs.symlinkSync(externalDir, breatherDir);
    }
    return result;
  };

  assert.throws(() => fixture.create({ moveNoClobber }).init(), /changed during the operation|ENOENT/i);
  assert.equal(swapped, true);
  assert.equal(fs.readFileSync(externalHook, "utf8"), "THIRD PARTY CONTENT\n");
});

test("third-party commands in similarly named directories are never removed", (t) => {
  const thirdParty = { type: "command", command: "/opt/acme/.breather/hook.sh --acme" };
  const fixture = makeFixture(
    t,
    `${JSON.stringify({ hooks: { Stop: [{ matcher: "", hooks: [thirdParty] }] } }, null, 2)}\n`
  );

  fixture.create().uninstall();

  assert.deepEqual(readJSON(fixture.settingsPath).hooks.Stop[0].hooks, [thirdParty]);
});

test("a settings file replaced before its no-clobber recovery link is preserved", (t) => {
  const original = '{"theme":"initial"}\n';
  const concurrent = '{"theme":"concurrent-writer"}\n';
  const fixture = makeFixture(t, original);
  fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
  fs.copyFileSync(fixture.sourceHook, fixture.hookPath);
  let injected = false;
  const moveNoClobber = (source, destination) => {
    if (
      !injected &&
      path.resolve(source) === path.resolve(fixture.settingsPath) &&
      path.basename(destination).includes(".recovery-")
    ) {
      injected = true;
      const replacement = path.join(path.dirname(fixture.settingsPath), "concurrent.json");
      fs.writeFileSync(replacement, concurrent);
      fs.renameSync(replacement, fixture.settingsPath);
    }
    return testMoveNoClobber(source, destination);
  };

  assert.throws(() => fixture.create({ moveNoClobber }).init(), /changed while it was being moved aside/i);
  assert.equal(injected, true);
  assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), concurrent);
  assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), fs.readFileSync(fixture.sourceHook, "utf8"));
});

test("a pre-existing recovery destination is never overwritten", (t) => {
  const fixture = makeFixture(t, '{"theme":"initial"}\n');
  let collision;
  const moveNoClobber = (source, destination) => {
    if (!collision && path.resolve(source) === path.resolve(fixture.settingsPath)) {
      collision = destination;
      fs.writeFileSync(collision, "THIRD PARTY SENTINEL\n");
      return false;
    }
    return testMoveNoClobber(source, destination);
  };

  fixture.create({ moveNoClobber }).init();

  assert.ok(collision);
  assert.equal(fs.readFileSync(collision, "utf8"), "THIRD PARTY SENTINEL\n");
  assert.equal(readJSON(fixture.settingsPath).theme, "initial");
});

test("the macOS atomic move helper never follows or enters a recovery destination", {
  skip: process.platform !== "darwin",
}, async (t) => {
  for (const kind of ["directory", "symlink-to-directory"]) {
    await t.test(`settings: ${kind}`, (t) => {
      const fixture = makeFixture(t, '{"theme":"initial"}\n');
      const fixedTime = 123456789;
      fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
      fs.copyFileSync(fixture.sourceHook, fixture.hookPath);
      fs.chmodSync(fixture.hookPath, 0o755);
      const collision = `${fixture.settingsPath}.recovery-${process.pid}-${fixedTime}-2`;
      const externalDir = path.join(fixture.root, `external-settings-${kind}`);
      fs.mkdirSync(externalDir);
      const fakeFs = Object.create(fs);
      let settingsReads = 0;
      fakeFs.readFileSync = (filepath, ...args) => {
        const contents = fs.readFileSync(filepath, ...args);
        if (path.resolve(filepath) === path.resolve(fixture.settingsPath)) {
          settingsReads += 1;
          if (settingsReads === 2) {
            if (kind === "directory") fs.mkdirSync(collision);
            else fs.symlinkSync(externalDir, collision);
          }
        }
        return contents;
      };

      fixture.create({ fs: fakeFs, now: () => fixedTime, moveNoClobber: undefined }).init();

      const collisionMetadata = fs.lstatSync(collision);
      assert.equal(
        kind === "directory" ? collisionMetadata.isDirectory() : collisionMetadata.isSymbolicLink(),
        true
      );
      assert.deepEqual(fs.readdirSync(externalDir), []);
      if (kind === "directory") assert.deepEqual(fs.readdirSync(collision), []);
      assert.equal(readJSON(fixture.settingsPath).theme, "initial");
    });

    await t.test(`hook: ${kind}`, (t) => {
      const fixture = makeFixture(t);
      const fixedTime = 223456789;
      const canonicalSettings = `${JSON.stringify({
        hooks: {
          Stop: [canonicalGroup(fixture.hookPath)],
          UserPromptSubmit: [canonicalGroup(fixture.hookPath)],
        },
      }, null, 2)}\n`;
      fs.mkdirSync(path.dirname(fixture.settingsPath), { recursive: true });
      fs.writeFileSync(fixture.settingsPath, canonicalSettings);
      fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
      fs.copyFileSync(path.join(__dirname, "..", "hook", "hook.legacy.sh"), fixture.hookPath);
      const collision = `${fixture.hookPath}.recovery-${process.pid}-${fixedTime}-2`;
      const externalDir = path.join(fixture.root, `external-hook-${kind}`);
      fs.mkdirSync(externalDir);
      const fakeFs = Object.create(fs);
      let injected = false;
      fakeFs.openSync = (filepath, ...args) => {
        const descriptor = fs.openSync(filepath, ...args);
        if (!injected && path.basename(filepath).startsWith("hook.sh.tmp-")) {
          injected = true;
          if (kind === "directory") fs.mkdirSync(collision);
          else fs.symlinkSync(externalDir, collision);
        }
        return descriptor;
      };

      fixture.create({ fs: fakeFs, now: () => fixedTime, moveNoClobber: undefined }).init();

      const collisionMetadata = fs.lstatSync(collision);
      assert.equal(injected, true);
      assert.equal(
        kind === "directory" ? collisionMetadata.isDirectory() : collisionMetadata.isSymbolicLink(),
        true
      );
      assert.deepEqual(fs.readdirSync(externalDir), []);
      if (kind === "directory") assert.deepEqual(fs.readdirSync(collision), []);
      assert.deepEqual(fs.readFileSync(fixture.hookPath), fs.readFileSync(fixture.sourceHook));
      assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), canonicalSettings);
    });
  }
});

test("no-clobber install preserves a settings file recreated by another process", (t) => {
  const original = '{"theme":"initial"}\n';
  const concurrent = '{"theme":"concurrent-writer"}\n';
  const fixture = makeFixture(t, original);
  const fakeFs = Object.create(fs);
  let injected = false;
  fakeFs.linkSync = (source, destination) => {
    if (
      !injected &&
      path.resolve(destination) === path.resolve(fixture.settingsPath) &&
      path.basename(source).includes(".tmp-")
    ) {
      injected = true;
      fs.writeFileSync(fixture.settingsPath, concurrent);
    }
    return fs.linkSync(source, destination);
  };

  assert.throws(() => fixture.create({ fs: fakeFs }).init(), /recreated by another process/i);
  assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), concurrent);
  const recovery = fs.readdirSync(path.dirname(fixture.settingsPath)).find((name) =>
    name.startsWith(`${path.basename(fixture.settingsPath)}.recovery-`)
  );
  assert.ok(recovery);
  assert.equal(
    fs.readFileSync(path.join(path.dirname(fixture.settingsPath), recovery), "utf8"),
    original
  );
});

test("a missing active settings file is restored from one interrupted recovery", (t) => {
  const fixture = makeFixture(t);
  const recovery = `${fixture.settingsPath}.recovery-123-456-789`;
  const canonical = `${JSON.stringify({
    hooks: {
      Stop: [canonicalGroup(fixture.hookPath)],
      UserPromptSubmit: [canonicalGroup(fixture.hookPath)],
    },
  }, null, 2)}\n`;
  fs.mkdirSync(path.dirname(recovery), { recursive: true });
  fs.writeFileSync(recovery, canonical, { mode: 0o640 });

  fixture.create().init();

  assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), canonical);
  assert.equal(fs.existsSync(recovery), false);
  assert.ok(backupFiles(fixture.settingsPath).some((backup) =>
    fs.readFileSync(backup, "utf8") === canonical
  ));
});

test("similarly prefixed recovery files are ignored and preserved", (t) => {
  const fixture = makeFixture(t);
  const sentinel = `${fixture.settingsPath}.recovery-third-party-note`;
  fs.mkdirSync(path.dirname(sentinel), { recursive: true });
  fs.writeFileSync(sentinel, "THIRD PARTY SENTINEL\n");

  fixture.create().init();

  assert.equal(fs.readFileSync(sentinel, "utf8"), "THIRD PARTY SENTINEL\n");
});

test("settings rewrites reject duplicate keys and imprecise numbers", async (t) => {
  for (const [name, contents] of [
    ["duplicate key", '{"theme":"a","theme":"b"}\n'],
    ["unsafe integer", '{"counter":9007199254740993}\n'],
    ["long decimal", '{"ratio":0.1234567890123456789012345}\n'],
  ]) {
    await t.test(name, (t) => {
      const fixture = makeFixture(t, contents);
      assert.throws(() => fixture.create().init(), /duplicate|preserved exactly/i);
      assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), contents);
    });
  }
});

test("unclosed shell syntax targeting the current hook is rejected", async (t) => {
  for (const suffix of [" '\"unterminated", " \\"]) {
    await t.test(JSON.stringify(suffix), (t) => {
      const fixture = makeFixture(t);
      const command = `${fixture.hookPath}${suffix}`;
      const contents = `${JSON.stringify({
        hooks: { Stop: [{ matcher: "", hooks: [{ type: "command", command }] }] },
      })}\n`;
      fs.mkdirSync(path.dirname(fixture.settingsPath), { recursive: true });
      fs.writeFileSync(fixture.settingsPath, contents);
      assert.throws(() => fixture.create().init(), /compound Breather hook/i);
      assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), contents);
    });
  }
});

test("compound commands are rejected when the exact hook path appears before, between, or after operators", async (t) => {
  const fixture = makeFixture(t);
  for (const [position, command] of [
    ["before", `${fixture.hookPath} && /opt/third-party`],
    ["between", `/opt/before; ${quoteShell(fixture.hookPath)}; /opt/after`],
    ["after", `/opt/third-party || sh ${quoteShell(fixture.hookPath)}`],
  ]) {
    await t.test(position, (t) => {
      const contents = `${JSON.stringify({
        hooks: { Stop: [{ matcher: "", hooks: [{ type: "command", command }] }] },
      })}\n`;
      fs.mkdirSync(path.dirname(fixture.settingsPath), { recursive: true });
      fs.writeFileSync(fixture.settingsPath, contents);
      assert.throws(() => fixture.create().init(), /compound Breather hook/i);
      assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), contents);
    });
  }
});

test("hook install and uninstall never overwrite or delete a concurrently replaced hook", async (t) => {
  const legacyHook = path.join(__dirname, "..", "hook", "hook.legacy.sh");

  await t.test("install: replacement immediately before move", (t) => {
    const fixture = makeFixture(t, '{}\n');
    fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
    fs.copyFileSync(legacyHook, fixture.hookPath);
    let injected = false;
    const moveNoClobber = (source, destination) => {
      if (!injected && path.resolve(source) === path.resolve(fixture.hookPath)) {
        injected = true;
        const replacement = path.join(path.dirname(source), "third-party-hook");
        fs.writeFileSync(replacement, "THIRD PARTY CONTENT\n");
        fs.renameSync(replacement, source);
      }
      return testMoveNoClobber(source, destination);
    };

    assert.throws(() => fixture.create({ moveNoClobber }).init(), /not a known Breather hook/i);
    assert.equal(injected, true);
    assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), "THIRD PARTY CONTENT\n");
  });

  await t.test("install: replacement after old hook was moved", (t) => {
    const fixture = makeFixture(t, '{}\n');
    fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
    fs.copyFileSync(legacyHook, fixture.hookPath);
    const fakeFs = Object.create(fs);
    let injected = false;
    fakeFs.linkSync = (source, destination) => {
      if (
        !injected &&
        path.resolve(destination) === path.resolve(fixture.hookPath) &&
        path.basename(source).includes(".tmp-")
      ) {
        injected = true;
        fs.writeFileSync(fixture.hookPath, "THIRD PARTY CONTENT\n");
      }
      return fs.linkSync(source, destination);
    };

    assert.throws(() => fixture.create({ fs: fakeFs }).init(), /created by another process/i);
    assert.equal(injected, true);
    assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), "THIRD PARTY CONTENT\n");
    assert.equal(
      fs.readdirSync(path.dirname(fixture.hookPath)).some((name) => name.startsWith("hook.sh.recovery-")),
      true
    );
  });

  await t.test("uninstall: replacement immediately before move", (t) => {
    const fixture = makeFixture(t, '{}\n');
    fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
    fs.copyFileSync(fixture.sourceHook, fixture.hookPath);
    let injected = false;
    const moveNoClobber = (source, destination) => {
      if (!injected && path.resolve(source) === path.resolve(fixture.hookPath)) {
        injected = true;
        const replacement = path.join(path.dirname(source), "third-party-hook");
        fs.writeFileSync(replacement, "THIRD PARTY CONTENT\n");
        fs.renameSync(replacement, source);
      }
      return testMoveNoClobber(source, destination);
    };

    assert.throws(() => fixture.create({ moveNoClobber }).uninstall(), /not a known Breather hook/i);
    assert.equal(injected, true);
    assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), "THIRD PARTY CONTENT\n");
  });

  await t.test("uninstall: replacement immediately after move", (t) => {
    const fixture = makeFixture(t, '{}\n');
    fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
    fs.copyFileSync(fixture.sourceHook, fixture.hookPath);
    let injected = false;
    const moveNoClobber = (source, destination) => {
      const moved = testMoveNoClobber(source, destination);
      if (!injected && path.resolve(source) === path.resolve(fixture.hookPath) && moved) {
        injected = true;
        fs.writeFileSync(fixture.hookPath, "THIRD PARTY CONTENT\n");
      }
      return moved;
    };

    fixture.create({ moveNoClobber }).uninstall();
    assert.equal(injected, true);
    assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), "THIRD PARTY CONTENT\n");
  });
});

test("unknown existing hook content is never overwritten or deleted", async (t) => {
  for (const action of ["init", "uninstall"]) {
    await t.test(action, (t) => {
      const originalSettings = action === "init"
        ? '{"theme":"must-stay-byte-identical"}\n'
        : `${JSON.stringify({
            theme: "must-stay-byte-identical",
            hooks: { Stop: [{ matcher: "", hooks: [{ type: "command", command: "PLACEHOLDER" }] }] },
          })}\n`;
      const fixture = makeFixture(t);
      const settingsBytes = action === "init"
        ? originalSettings
        : originalSettings.replace("PLACEHOLDER", fixture.hookPath);
      fs.mkdirSync(path.dirname(fixture.settingsPath), { recursive: true });
      fs.writeFileSync(fixture.settingsPath, settingsBytes);
      fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
      fs.writeFileSync(fixture.hookPath, "THIRD PARTY CONTENT\n");
      assert.throws(() => fixture.create()[action](), /not a known Breather hook/i);
      assert.equal(fs.readFileSync(fixture.hookPath, "utf8"), "THIRD PARTY CONTENT\n");
      assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), settingsBytes);
    });
  }
});

test("every known legacy hook fingerprint upgrades safely", async (t) => {
  for (const filename of [
    "hook.legacy.sh",
    "hook.legacy-p0.sh",
    "hook.legacy-pre-auth.sh",
    "hook.legacy-auth-v1.sh",
    "hook.legacy-auth-v2.sh",
  ]) {
    await t.test(filename, (t) => {
      const fixture = makeFixture(t, "{}\n");
      fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
      fs.copyFileSync(path.join(__dirname, "..", "hook", filename), fixture.hookPath);

      fixture.create().init();

      assert.deepEqual(fs.readFileSync(fixture.hookPath), fs.readFileSync(fixture.sourceHook));
      const commands = allBreatherCommands(readJSON(fixture.settingsPath));
      assert.equal(commands.length, 2);
      assert.deepEqual(commands.map(({ eventName }) => eventName).sort(), ["Stop", "UserPromptSubmit"]);
    });
  }
});

test("production CLI workers remain bound when parent paths are replaced", async (t) => {
  for (const target of ["settings-init", "hook-init"]) {
    await t.test(target, async (t) => {
      const fixture = makeFixture(t, '{}\n');
      const claudeDir = path.dirname(fixture.settingsPath);
      const breatherDir = path.dirname(fixture.hookPath);
      fs.mkdirSync(breatherDir, { recursive: true });
      const targetDir = target === "settings-init" ? claudeDir : breatherDir;
      const movedDir = path.join(fixture.root, `moved-${target}`);
      const externalDir = path.join(fixture.root, `external-${target}`);
      const externalFile = path.join(
        externalDir,
        target === "settings-init" ? "settings.json" : "hook.sh"
      );
      const ready = path.join(fixture.root, `ready-${target}`);
      const proceed = path.join(fixture.root, `continue-${target}`);
      fs.mkdirSync(externalDir);
      fs.writeFileSync(externalFile, "THIRD PARTY CONTENT\n");
      const child = spawn(process.execPath, [cliPath, "init"], {
        env: {
          ...process.env,
          HOME: fixture.homeDir,
          BREATHER_TEST_PAUSE_ACTION: target,
          BREATHER_TEST_READY_FILE: ready,
          BREATHER_TEST_CONTINUE_FILE: proceed,
        },
        stdio: ["ignore", "pipe", "pipe"],
      });
      let stderr = "";
      child.stderr.setEncoding("utf8");
      child.stderr.on("data", (chunk) => { stderr += chunk; });
      await waitForFile(ready);
      fs.renameSync(targetDir, movedDir);
      fs.symlinkSync(externalDir, targetDir);
      fs.writeFileSync(proceed, "continue\n");
      const exitCode = await new Promise((resolve) => child.on("close", resolve));

      assert.equal(exitCode, 0, stderr);
      assert.equal(fs.readFileSync(externalFile, "utf8"), "THIRD PARTY CONTENT\n");
      const installed = path.join(
        movedDir,
        target === "settings-init" ? "settings.json" : "hook.sh"
      );
      assert.equal(fs.existsSync(installed), true);
    });
  }
});

test("production init installs the hook before it starts changing settings", async (t) => {
  const fixture = makeFixture(t, '{}\n');
  const ready = path.join(fixture.root, "settings-worker-ready");
  const proceed = path.join(fixture.root, "settings-worker-continue");
  const child = spawn(process.execPath, [cliPath, "init"], {
    env: {
      ...process.env,
      HOME: fixture.homeDir,
      BREATHER_TEST_PAUSE_ACTION: "settings-init",
      BREATHER_TEST_READY_FILE: ready,
      BREATHER_TEST_CONTINUE_FILE: proceed,
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stderr = "";
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => { stderr += chunk; });

  await waitForFile(ready);
  assert.equal(fs.readFileSync(fixture.settingsPath, "utf8"), '{}\n');
  assert.equal(
    fs.readFileSync(fixture.hookPath, "utf8"),
    fs.readFileSync(path.join(__dirname, "..", "hook", "hook.sh"), "utf8")
  );
  fs.writeFileSync(proceed, "continue\n");
  const exitCode = await new Promise((resolve) => child.on("close", resolve));
  assert.equal(exitCode, 0, stderr);
  assert.equal(Array.isArray(readJSON(fixture.settingsPath).hooks.Stop), true);
  assert.equal(Array.isArray(readJSON(fixture.settingsPath).hooks.UserPromptSubmit), true);
});

test("production init and uninstall reject a FIFO settings file without blocking or changing the hook", async (t) => {
  for (const action of ["init", "uninstall"]) {
    await t.test(action, (t) => {
      const fixture = makeFixture(t);
      fs.mkdirSync(path.dirname(fixture.settingsPath), { recursive: true });
      const fifo = spawnSync("mkfifo", [fixture.settingsPath], { encoding: "utf8" });
      assert.equal(fifo.status, 0, fifo.stderr);
      fs.mkdirSync(path.dirname(fixture.hookPath), { recursive: true });
      const installed = fs.readFileSync(path.join(__dirname, "..", "hook", "hook.sh"));
      fs.writeFileSync(fixture.hookPath, installed);

      const result = spawnSync(process.execPath, [cliPath, action], {
        env: { ...process.env, HOME: fixture.homeDir },
        encoding: "utf8",
        timeout: 3000,
      });

      assert.equal(result.error?.code, undefined, `command blocked: ${result.error?.message || ""}`);
      assert.equal(result.status, 1);
      assert.match(result.stderr, /not a regular file/i);
      assert.equal(fs.lstatSync(fixture.settingsPath).isFIFO(), true);
      assert.deepEqual(fs.readFileSync(fixture.hookPath), installed);
    });
  }
});
