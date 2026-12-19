const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");
const test = require("node:test");

const sourcePath = path.join(__dirname, "..", "hook", "codex.sh");
const token = "b2".repeat(32);
const digest = (value) => crypto.createHash("sha256").update(value).digest("hex").slice(0, 32);

function payload(event, overrides = {}) {
  return JSON.stringify({
    hook_event_name: event,
    session_id: "private-session-sentinel",
    turn_id: "private-turn-sentinel",
    prompt: "private-prompt-sentinel",
    cwd: "/private/project-sentinel",
    transcript_path: "/private/transcript-sentinel",
    last_assistant_message: "private-response-sentinel",
    ...overrides,
  });
}

function run(input, { tokenKind = "file", tokenMode = 0o600, secret = token, curlExit = 0 } = {}) {
  const fixture = fs.mkdtempSync(path.join(os.tmpdir(), "breather-codex-hook-test-"));
  const hook = path.join(fixture, "codex.sh");
  const curl = path.join(fixture, "curl");
  const args = path.join(fixture, "args");
  const body = path.join(fixture, "body");
  const auth = path.join(fixture, "auth-token");
  if (tokenKind === "file") {
    fs.writeFileSync(auth, `${secret}\n`, { mode: tokenMode });
    fs.chmodSync(auth, tokenMode);
  } else if (tokenKind === "symlink") {
    const target = path.join(fixture, "private-token");
    fs.writeFileSync(target, `${secret}\n`, { mode: 0o600 });
    fs.symlinkSync(target, auth);
  } else if (tokenKind === "directory") {
    fs.mkdirSync(auth);
  }
  fs.writeFileSync(curl, [
    "#!/bin/sh",
    'printf \'%s\\n\' "$@" > "$BREATHER_TEST_ARGS"',
    'cat > "$BREATHER_TEST_BODY"',
    'printf \'fake output\\n\'',
    'printf \'fake diagnostic\\n\' >&2',
    `exit ${curlExit}`,
  ].join("\n"), { mode: 0o755 });
  fs.writeFileSync(hook, fs.readFileSync(sourcePath, "utf8")
    .replace("CURL_BIN=/usr/bin/curl", `CURL_BIN='${curl.replaceAll("'", `'"'"'`)}'`), { mode: 0o755 });
  try {
    const result = spawnSync("/bin/bash", [hook], {
      input, encoding: "utf8", timeout: 4000, maxBuffer: 2 * 1024 * 1024,
      env: { ...process.env, BREATHER_TEST_ARGS: args, BREATHER_TEST_BODY: body },
    });
    return {
      ...result,
      args: fs.existsSync(args) ? fs.readFileSync(args, "utf8") : null,
      body: fs.existsSync(body) ? fs.readFileSync(body, "utf8") : null,
    };
  } finally {
    fs.rmSync(fixture, { recursive: true, force: true });
  }
}

function assertNeutral(result, event) {
  assert.equal(result.error, undefined);
  assert.equal(result.status, 0);
  assert.equal(result.stdout, event === "Stop" ? "{}\n" : "");
  assert.equal(result.stderr, "");
}

for (const event of ["UserPromptSubmit", "Stop", "Interrupt", "SessionEnd"]) {
  test(`Codex ${event} sends only namespaced anonymous metadata and neutral output`, () => {
    const result = run(payload(event));
    assertNeutral(result, event);
    const body = JSON.parse(result.body);
    assert.deepEqual(Object.keys(body).sort(), ["event", "nonce", "provider", "sent_at", "source_id", "turn_id", "v"]);
    assert.equal(body.v, 3);
    assert.equal(body.provider, "codex");
    assert.equal(body.event, event);
    assert.equal(body.source_id, digest(`breather-codex-session-v3\0${token}\0private-session-sentinel`));
    assert.equal(body.turn_id, event === "SessionEnd" ? null : digest(`breather-codex-turn-v3\0${token}\0private-session-sentinel\0private-turn-sentinel`));
    assert.ok(Math.abs(Date.now() / 1000 - body.sent_at) < 5);
    assert.match(body.nonce, /^[0-9a-f]{32}$/);
    const signature = crypto.createHmac("sha256", Buffer.from(token, "hex"))
      .update(`breather-http-auth-v1\0POST\0/event\0${result.body}`).digest("hex");
    assert.match(result.args, new RegExp(`X-Breather-Signature: ${signature}`));
    assert.equal(result.args.split("\n")[0], "-q");
    assert.match(result.args, /--noproxy\n\*/);
    assert.match(result.args, /--connect-timeout\n0\.25/);
    assert.match(result.args, /--max-time\n1/);
    assert.match(result.args, /--data-binary\n@-/);
    assert.match(result.args, /http:\/\/127\.0\.0\.1:17422\/event/);
    assert.doesNotMatch(`${result.body}\n${result.args}`, /private-|transcript|prompt|response|cwd|X-Breather-Token/);
    assert.ok(!`${result.body}\n${result.args}`.includes(token));
  });
}

test("Codex identifiers are stable, separate sessions/turns, and never collide with Claude namespace", () => {
  const one = JSON.parse(run(payload("UserPromptSubmit")).body);
  const repeat = JSON.parse(run(payload("Stop")).body);
  const next = JSON.parse(run(payload("UserPromptSubmit", { turn_id: "next-turn" })).body);
  const other = JSON.parse(run(payload("UserPromptSubmit", { session_id: "other-session" })).body);
  assert.equal(one.source_id, repeat.source_id);
  assert.equal(one.turn_id, repeat.turn_id);
  assert.notEqual(one.nonce, repeat.nonce);
  assert.notEqual(one.turn_id, next.turn_id);
  assert.equal(one.source_id, next.source_id);
  assert.notEqual(one.source_id, other.source_id);
  assert.notEqual(one.turn_id, other.turn_id);
  assert.notEqual(one.source_id, digest(`breather-session-v2\0${token}\0private-session-sentinel`));
});

test("Codex SessionEnd requires only a session and deliberately omits turn identity", () => {
  const result = run(payload("SessionEnd", { turn_id: undefined }));
  assertNeutral(result, "SessionEnd");
  assert.equal(JSON.parse(result.body).turn_id, null);
});

for (const [name, input, knownEvent] of [
  ["malformed JSON", "{"],
  ["JSON null", "null"],
  ["array", `[{"hook_event_name":"Stop","session_id":"x","turn_id":"y"}]`],
  ["XML", '<?xml version="1.0"?><plist><dict><key>hook_event_name</key><string>Stop</string></dict></plist>'],
  ["unsupported event", payload("PreToolUse")],
  ["missing session", payload("Stop", { session_id: undefined }), "Stop"],
  ["empty session", payload("Stop", { session_id: "" }), "Stop"],
  ["numeric session", payload("Stop", { session_id: 123 }), "Stop"],
  ["null session", payload("Stop", { session_id: null }), "Stop"],
  ["missing turn", payload("Stop", { turn_id: undefined }), "Stop"],
  ["empty turn", payload("Interrupt", { turn_id: "" })],
  ["object turn", payload("Stop", { turn_id: { value: "spoof" } }), "Stop"],
  ["oversized identity", payload("Stop", { turn_id: "x".repeat(257) }), "Stop"],
  ["control character identity", payload("Stop", { session_id: "one\ntwo" }), "Stop"],
  ["trailing newline identity", payload("Stop", { session_id: "one\n" }), "Stop"],
  ["trailing newline event", payload("Stop\n")],
  ["NUL identity", payload("Stop", { session_id: "one\u0000two" }), "Stop"],
  ["NUL turn identity", payload("Stop", { turn_id: "one\u0000two" }), "Stop"],
  ["NUL event", payload("St\u0000op")],
  ["literal NUL input", payload("Stop").replace("private-session", "private\u0000-session")],
  ["shell-like identity", payload("Stop", { session_id: "$(touch /tmp/never-run)" }), "Stop"],
  ["oversized input", " ".repeat(1048577)],
]) {
  test(`Codex rejects ${name} without a request or user-visible error`, () => {
    const result = run(input);
    assert.equal(result.body, null);
    assert.equal(result.args, null);
    assertNeutral(result, knownEvent);
  });
}

test("Codex discards private NUL-containing content without changing valid metadata", () => {
  const result = run(payload("Stop", { prompt: "private\u0000content", cwd: "private\u0000path" }));
  assertNeutral(result, "Stop");
  assert.equal(JSON.parse(result.body).source_id,
    digest(`breather-codex-session-v3\0${token}\0private-session-sentinel`));
  assert.doesNotMatch(result.body, /private|prompt|cwd/);
});

for (const [name, options] of [
  ["missing token", { tokenKind: "missing" }],
  ["token symlink", { tokenKind: "symlink" }],
  ["token directory", { tokenKind: "directory" }],
  ["public token permissions", { tokenMode: 0o644 }],
  ["invalid token format", { secret: "malformed" }],
]) {
  test(`Codex rejects ${name} with neutral Stop JSON`, () => {
    const result = run(payload("Stop"), options);
    assertNeutral(result, "Stop");
    assert.equal(result.body, null);
  });
}

test("Codex closed-app and delivery failures never inject context or block a turn", () => {
  for (const event of ["UserPromptSubmit", "Stop", "Interrupt", "SessionEnd"]) {
    assertNeutral(run(payload(event), { curlExit: 7 }), event);
  }
});

test("Codex adapter production paths cannot be overridden or invoke another provider", () => {
  const script = fs.readFileSync(sourcePath, "utf8");
  assert.doesNotMatch(script, /BREATHER_TEST_|systemMessage|decision|\.claude|claude\s/);
  assert.match(script, /CURL_BIN=\/usr\/bin\/curl/);
  assert.match(script, /\/usr\/bin\/env -i PATH=\/usr\/bin:\/bin/);
  assert.match(script, /O_NOFOLLOW/);
  const installer = fs.readFileSync(path.join(__dirname, "..", "src-tauri", "src", "codex_install.rs"), "utf8").split("#[cfg(test)]")[0];
  assert.doesNotMatch(installer, /\.claude|settings\.json|Command::|trusted|trust_level/);
});
