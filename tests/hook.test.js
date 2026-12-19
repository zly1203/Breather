const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");
const test = require("node:test");

const hookScript = path.join(__dirname, "..", "hook", "hook.sh");
const authToken = "a1".repeat(32);

function digest(value) {
  return crypto.createHash("sha256").update(value).digest("hex").slice(0, 32);
}

function requestSignature(method, requestPath, body, token = authToken) {
  const prefix = Buffer.from(`breather-http-auth-v1\0${method}\0${requestPath}\0`, "utf8");
  return crypto
    .createHmac("sha256", Buffer.from(token, "hex"))
    .update(Buffer.concat([prefix, Buffer.from(body, "utf8")]))
    .digest("hex");
}

function runHook(
  input,
  {
    curlExit = 0,
    httpStatus = "200",
    token = authToken,
    tokenKind = "file",
    tokenMode = 0o600,
  } = {}
) {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "breather-hook-test-"));
  const testHookScript = path.join(tempDir, "hook.sh");
  const curlPath = path.join(tempDir, "curl");
  const capturedArgs = path.join(tempDir, "curl-args");
  const capturedBody = path.join(tempDir, "curl-body");
  const capturedHeaders = path.join(tempDir, "curl-headers");
  const curlrcRead = path.join(tempDir, "curlrc-read");
  const tokenPath = path.join(tempDir, "auth-token");

  if (tokenKind === "file") {
    fs.writeFileSync(tokenPath, `${token}\n`, { mode: tokenMode });
    fs.chmodSync(tokenPath, tokenMode);
  } else if (tokenKind === "symlink") {
    const target = path.join(tempDir, "auth-token-target");
    fs.writeFileSync(target, `${token}\n`, { mode: 0o600 });
    fs.symlinkSync(target, tokenPath);
  } else if (tokenKind === "directory") {
    fs.mkdirSync(tokenPath);
  }

  fs.writeFileSync(
    curlPath,
    [
      "#!/bin/sh",
      'printf \'%s\\n\' "$@" > "$BREATHER_TEST_CURL_ARGS"',
      '[ "$1" = "-q" ] || printf \'unsafe\\n\' > "$BREATHER_TEST_CURLRC_READ"',
      ': > "$BREATHER_TEST_CURL_HEADERS"',
      'previous=""',
      'for argument do',
      '  if [ "$previous" = "--header" ]; then',
      '    case "$argument" in',
      '      @*) cat "${argument#@}" >> "$BREATHER_TEST_CURL_HEADERS" ;;',
      '      *) printf \'%s\\n\' "$argument" >> "$BREATHER_TEST_CURL_HEADERS" ;;',
      '    esac',
      '  fi',
      '  previous="$argument"',
      'done',
      'cat > "$BREATHER_TEST_CURL_BODY"',
      `printf '${httpStatus}'`,
      'printf \'fake curl diagnostic\\n\' >&2',
      `exit ${curlExit}`,
      "",
    ].join("\n"),
    { mode: 0o755 }
  );
  const productionHook = fs.readFileSync(hookScript, "utf8");
  const quotedCurlPath = `'${curlPath.replaceAll("'", `'"'"'`)}'`;
  fs.writeFileSync(
    testHookScript,
    productionHook.replace("CURL_BIN=/usr/bin/curl", `CURL_BIN=${quotedCurlPath}`),
    { mode: 0o755 }
  );

  try {
    const result = spawnSync("/bin/bash", [testHookScript], {
      input,
      encoding: "utf8",
      env: {
        ...process.env,
        BREATHER_TEST_CURL_ARGS: capturedArgs,
        BREATHER_TEST_CURL_BODY: capturedBody,
        BREATHER_TEST_CURL_HEADERS: capturedHeaders,
        BREATHER_TEST_CURLRC_READ: curlrcRead,
      },
    });
    return {
      ...result,
      curlArgs: fs.existsSync(capturedArgs) ? fs.readFileSync(capturedArgs, "utf8") : null,
      curlBody: fs.existsSync(capturedBody) ? fs.readFileSync(capturedBody, "utf8") : null,
      curlHeaders: fs.existsSync(capturedHeaders)
        ? fs.readFileSync(capturedHeaders, "utf8")
        : null,
      curlrcRead: fs.existsSync(curlrcRead),
    };
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
}

test("the production hook has no environment-controlled test override", () => {
  const source = fs.readFileSync(hookScript, "utf8");
  assert.doesNotMatch(source, /BREATHER_TEST_/);
  assert.match(source, /TOKEN_FILE="\$\{0%\/\*\}\/auth-token"/);
  assert.match(source, /\/usr\/bin\/env -i PATH=\/usr\/bin:\/bin/);
  assert.match(source, /CURL_BIN=\/usr\/bin\/curl/);
});

test("a rogue listener sees a one-request proof but never the signing secret", () => {
  const result = runHook(privatePayload("UserPromptSubmit"));
  const observable = `${result.curlArgs}\n${result.curlHeaders}\n${result.curlBody}`;

  assert.match(result.curlHeaders, /X-Breather-Signature: [0-9a-f]{64}/);
  assert.match(result.curlBody, /"sent_at":\d+/);
  assert.match(result.curlBody, /"nonce":"[0-9a-f]{32}"/);
  assert.doesNotMatch(observable, new RegExp(authToken));
  assert.doesNotMatch(observable, /X-Breather-Token/i);
});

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
    const body = JSON.parse(result.curlBody);
    assert.equal(body.v, 2);
    assert.equal(body.event, event);
    assert.equal(
      body.source_id,
      digest(`breather-session-v2\0${authToken}\0private-session-sentinel`)
    );
    assert.equal(
      body.turn_id,
      digest(
        `breather-turn-v2\0${authToken}\0private-session-sentinel\0private-prompt-sentinel`
      )
    );
    assert.equal(Number.isSafeInteger(body.sent_at), true);
    assert.ok(Math.abs(Math.floor(Date.now() / 1000) - body.sent_at) <= 5);
    assert.match(body.nonce, /^[0-9a-f]{32}$/);

    const signature = result.curlHeaders
      .split("\n")
      .find((header) => header.startsWith("X-Breather-Signature: "))
      ?.slice("X-Breather-Signature: ".length);
    assert.equal(signature, requestSignature("POST", "/event", result.curlBody));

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
    assert.match(result.curlArgs, /--noproxy\n\*/);
    assert.match(result.curlArgs, /--data-binary\n@-/);
    assert.equal(result.curlArgs.split("\n")[0], "-q");
    assert.equal(result.curlrcRead, false);
    assert.match(result.curlHeaders, /^Content-Type: application\/json$/m);
    assert.doesNotMatch(result.curlHeaders, /X-Breather-Token/i);
    assert.doesNotMatch(result.curlArgs, new RegExp(authToken));
    assert.doesNotMatch(result.curlBody, new RegExp(authToken));
    assert.doesNotMatch(result.curlHeaders, new RegExp(authToken));
    assert.doesNotMatch(result.stdout, new RegExp(authToken));
    assert.doesNotMatch(result.stderr, new RegExp(authToken));
  });
}

for (const tokenCase of [
  { name: "missing", tokenKind: "missing" },
  { name: "symlink", tokenKind: "symlink" },
  { name: "directory", tokenKind: "directory" },
  { name: "overly broad permissions", tokenMode: 0o644 },
  { name: "invalid contents", token: "not-a-token" },
]) {
  test(`an unsafe ${tokenCase.name} auth token never sends a request`, () => {
    const result = runHook(privatePayload("UserPromptSubmit"), tokenCase);

    assert.equal(result.status, 0);
    assert.equal(result.stdout, "");
    assert.equal(result.stderr, "");
    assert.equal(result.curlArgs, null);
    assert.equal(result.curlBody, null);
    assert.equal(result.curlHeaders, null);
  });
}

test("Stop keeps the existing fail-open warning when authentication is unavailable", () => {
  const result = runHook(privatePayload("Stop"), { tokenKind: "missing" });

  assert.equal(result.status, 0);
  assert.equal(result.stderr, "");
  assert.deepEqual(JSON.parse(result.stdout), {
    systemMessage:
      "[Breather] This interaction could not be saved. Open Breather to check that it is running and able to save your history.",
  });
});

test("a missing prompt_id is a supported older-Claude payload", () => {
  const result = runHook(
    privatePayload("Stop", { prompt_id: undefined })
  );

  assert.equal(result.status, 0);
  const body = JSON.parse(result.curlBody);
  assert.equal(body.v, 2);
  assert.equal(body.event, "Stop");
  assert.equal(
    body.source_id,
    digest(`breather-session-v2\0${authToken}\0private-session-sentinel`)
  );
  assert.equal(body.turn_id, null);
  assert.match(body.nonce, /^[0-9a-f]{32}$/);
});

test("opaque identifiers are scoped to one Breather installation", () => {
  const first = runHook(privatePayload("UserPromptSubmit"), { token: "a1".repeat(32) });
  const second = runHook(privatePayload("UserPromptSubmit"), { token: "b2".repeat(32) });

  const firstBody = JSON.parse(first.curlBody);
  const secondBody = JSON.parse(second.curlBody);
  assert.notEqual(firstBody.source_id, secondBody.source_id);
  assert.notEqual(firstBody.turn_id, secondBody.turn_id);
});

test("a missing session_id keeps the event but emits no identifiers", () => {
  const result = runHook(privatePayload("Stop", { session_id: undefined }));

  assert.equal(result.status, 0);
  const body = JSON.parse(result.curlBody);
  assert.equal(body.v, 2);
  assert.equal(body.event, "Stop");
  assert.equal(body.source_id, null);
  assert.equal(body.turn_id, null);
  assert.match(body.nonce, /^[0-9a-f]{32}$/);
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
