const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");
const test = require("node:test");

const hookScript = path.join(__dirname, "..", "hook", "hook.sh");

function digest(value) {
  return crypto.createHash("sha256").update(value).digest("hex").slice(0, 32);
}

function runHook(input, { curlExit = 0, httpStatus = "200" } = {}) {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "breather-hook-test-"));
  const curlPath = path.join(tempDir, "curl");
  const capturedArgs = path.join(tempDir, "curl-args");
  const capturedBody = path.join(tempDir, "curl-body");
  fs.writeFileSync(
    curlPath,
    [
      "#!/bin/sh",
      'printf \'%s\\n\' "$@" > "$BREATHER_TEST_CURL_ARGS"',
      'cat > "$BREATHER_TEST_CURL_BODY"',
      `printf '${httpStatus}'`,
      'printf \'fake curl diagnostic\\n\' >&2',
      `exit ${curlExit}`,
      "",
    ].join("\n"),
    { mode: 0o755 }
  );

  try {
    const result = spawnSync("/bin/bash", [hookScript], {
      input,
      encoding: "utf8",
      env: {
        ...process.env,
        BREATHER_TEST_CURL_BIN: curlPath,
        BREATHER_TEST_CURL_ARGS: capturedArgs,
        BREATHER_TEST_CURL_BODY: capturedBody,
      },
    });
    return {
      ...result,
      curlArgs: fs.existsSync(capturedArgs) ? fs.readFileSync(capturedArgs, "utf8") : null,
      curlBody: fs.existsSync(capturedBody) ? fs.readFileSync(capturedBody, "utf8") : null,
    };
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
}

function privatePayload(event, overrides = {}) {
  return `${JSON.stringify({
    hook_event_name: event,
    session_id: "private-session-sentinel",
    prompt_id: "private-prompt-sentinel",
    prompt: "private-prompt-content-sentinel",
    cwd: "/private/project-sentinel",
    transcript_path: "/private/transcript-sentinel.jsonl",
    last_assistant_message: "private-response-sentinel",
    background_task: "private-background-sentinel",
    ...overrides,
  })}\n`;
}

for (const event of ["UserPromptSubmit", "Stop"]) {
  test(`${event} sends only the minimal anonymous event`, () => {
    const result = runHook(privatePayload(event));

    assert.equal(result.status, 0);
    assert.equal(result.stdout, "");
    assert.equal(result.stderr, "");
    assert.deepEqual(JSON.parse(result.curlBody), {
      v: 1,
      event,
      source_id: digest("breather-session-v1\0private-session-sentinel"),
      turn_id: digest(
        "breather-turn-v1\0private-session-sentinel\0private-prompt-sentinel"
      ),
    });

    const observable = `${result.curlArgs}\n${result.curlBody}\n${result.stdout}\n${result.stderr}`;
    for (const secret of [
      "private-session-sentinel",
      "private-prompt-sentinel",
      "private-prompt-content-sentinel",
      "/private/project-sentinel",
      "/private/transcript-sentinel.jsonl",
      "private-response-sentinel",
      "private-background-sentinel",
    ]) {
      assert.doesNotMatch(observable, new RegExp(secret.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
    }
    assert.match(result.curlArgs, /--connect-timeout\n0\.25/);
    assert.match(result.curlArgs, /--max-time\n1/);
    assert.match(result.curlArgs, /--data-binary\n@-/);
  });
}

test("a missing prompt_id is a supported older-Claude payload", () => {
  const result = runHook(
    privatePayload("Stop", { prompt_id: undefined })
  );

  assert.equal(result.status, 0);
  assert.deepEqual(JSON.parse(result.curlBody), {
    v: 1,
    event: "Stop",
    source_id: digest("breather-session-v1\0private-session-sentinel"),
    turn_id: null,
  });
});

test("a missing session_id keeps the event but emits no identifiers", () => {
  const result = runHook(privatePayload("Stop", { session_id: undefined }));

  assert.equal(result.status, 0);
  assert.deepEqual(JSON.parse(result.curlBody), {
    v: 1,
    event: "Stop",
    source_id: null,
    turn_id: null,
  });
});

for (const input of [
  "not json\n",
  "{}\n",
  privatePayload("PostToolUse"),
  privatePayload("Stop", { hook_event_name: 42 }),
]) {
  test(`malformed or unsupported input is ignored silently: ${JSON.stringify(input.slice(0, 18))}`, () => {
    const result = runHook(input);

    assert.equal(result.status, 0);
    assert.equal(result.stdout, "");
    assert.equal(result.stderr, "");
    assert.equal(result.curlArgs, null);
    assert.equal(result.curlBody, null);
  });
}

test("UserPromptSubmit fails open and stays silent when the app is unavailable", () => {
  const result = runHook(privatePayload("UserPromptSubmit"), { curlExit: 7, httpStatus: "000" });

  assert.equal(result.status, 0);
  assert.equal(result.stdout, "");
  assert.equal(result.stderr, "");
});

for (const failure of [
  { name: "connection failure", curlExit: 7, httpStatus: "000" },
  { name: "non-200 response", curlExit: 0, httpStatus: "503" },
]) {
  test(`Stop fails open with the existing warning on ${failure.name}`, () => {
    const result = runHook(privatePayload("Stop"), failure);

    assert.equal(result.status, 0);
    assert.equal(result.stderr, "");
    assert.deepEqual(JSON.parse(result.stdout), {
      systemMessage:
        "[Breather] This interaction could not be saved. Open Breather to check that it is running and able to save your history.",
    });
  });
}
