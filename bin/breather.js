#!/usr/bin/env node

const fs = require("node:fs");
const crypto = require("node:crypto");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");
const { TextDecoder } = require("node:util");

class BreatherCliError extends Error {
  constructor(message, options) {
    super(message, options);
    this.name = "BreatherCliError";
  }
}

function isObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function validateLosslessJson(text) {
  let index = 0;
  const fail = (message) => {
    throw new SyntaxError(`${message} at byte ${index}`);
  };
  const whitespace = () => {
    while (/\s/.test(text[index] || "")) index += 1;
  };
  const string = () => {
    if (text[index++] !== '"') fail("expected string");
    const start = index - 1;
    let escaped = false;
    while (index < text.length) {
      const character = text[index++];
      if (escaped) escaped = false;
      else if (character === "\\") escaped = true;
      else if (character === '"') return JSON.parse(text.slice(start, index));
      else if (character < " ") fail("control character in string");
    }
    fail("unterminated string");
  };
  const value = () => {
    whitespace();
    if (text[index] === "{") {
      index += 1;
      whitespace();
      const keys = new Set();
      if (text[index] === "}") return void (index += 1);
      while (true) {
        const key = string();
        if (keys.has(key)) fail(`duplicate object key ${JSON.stringify(key)}`);
        keys.add(key);
        whitespace();
        if (text[index++] !== ":") fail("expected colon");
        value();
        whitespace();
        if (text[index] === "}") return void (index += 1);
        if (text[index++] !== ",") fail("expected comma");
        whitespace();
      }
    }
    if (text[index] === "[") {
      index += 1;
      whitespace();
      if (text[index] === "]") return void (index += 1);
      while (true) {
        value();
        whitespace();
        if (text[index] === "]") return void (index += 1);
        if (text[index++] !== ",") fail("expected comma");
      }
    }
    if (text[index] === '"') return void string();
    for (const literal of ["true", "false", "null"]) {
      if (text.startsWith(literal, index)) {
        index += literal.length;
        return;
      }
    }
    const match = text.slice(index).match(/^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?/);
    if (!match) fail("invalid JSON value");
    const token = match[0];
    index += token.length;
    if (!/[.eE]/.test(token)) {
      const integer = BigInt(token);
      if (integer > BigInt(Number.MAX_SAFE_INTEGER) || integer < BigInt(Number.MIN_SAFE_INTEGER)) {
        fail(`integer ${token} cannot be preserved exactly by this CLI`);
      }
    } else if (!Number.isFinite(Number(token)) || JSON.stringify(Number(token)) !== token) {
      fail(`number ${token} cannot be preserved exactly by this CLI`);
    }
  };
  value();
  whitespace();
  if (index !== text.length) fail("trailing JSON content");
}

function isBreatherCommand(command, exactHookPaths = []) {
  if (typeof command !== "string") return false;
  if (hasShellOperator(command)) return false;

  return commandTargetsHook(command, exactHookPaths);
}

function commandTargetsHook(command, exactHookPaths) {
  if (typeof command !== "string") return false;

  const trimmed = command.trimStart();
  if (
    exactHookPaths.some(
      (hookPath) =>
        trimmed === hookPath ||
        (trimmed.startsWith(hookPath) && /^\s/.test(trimmed.slice(hookPath.length)))
    )
  ) {
    return true;
  }

  const tokens = shellTokens(command);
  const candidate = ["sh", "bash", "/bin/sh", "/bin/bash"].includes(tokens[0])
    ? tokens[1]
    : tokens[0];
  if (!candidate || candidate.includes("=")) return false;
  return exactHookPaths.includes(candidate);
}

function hasAmbiguousBreatherCommand(handler, exactHookPaths) {
  return (
    isObject(handler) &&
    handler.type === "command" &&
    typeof handler.command === "string" &&
    hasShellOperator(handler.command) &&
    commandContainsExactPath(handler.command, exactHookPaths)
  );
}

function commandContainsExactPath(command, exactHookPaths) {
  const words = [];
  let word = "";
  let quote = null;
  let escaped = false;
  const finishWord = () => {
    if (word) words.push(word);
    word = "";
  };

  for (let index = 0; index < command.length; index += 1) {
    const character = command[index];
    if (escaped) {
      word += character;
      escaped = false;
    } else if (character === "\\" && quote !== "'") {
      escaped = true;
    } else if (quote) {
      if (character === quote) quote = null;
      else word += character;
    } else if (character === "'" || character === '"') {
      quote = character;
    } else if (/\s/.test(character) || /[;&|<>`]/.test(character)) {
      finishWord();
    } else if (character === "$" && command[index + 1] === "(") {
      finishWord();
      index += 1;
    } else {
      word += character;
    }
  }
  finishWord();
  return words.some((candidate) => exactHookPaths.includes(candidate));
}

function hasShellOperator(command) {
  let quote = null;
  let escaped = false;
  for (let index = 0; index < command.length; index += 1) {
    const character = command[index];
    if (escaped) escaped = false;
    else if (character === "\\" && quote !== "'") escaped = true;
    else if (quote) {
      if (character === quote) quote = null;
      else if (quote !== "'" && character === "`") return true;
      else if (quote !== "'" && character === "$" && command[index + 1] === "(") return true;
    } else if (character === "'" || character === '"') quote = character;
    else if (/[;&|<>\r\n`]/.test(character)) return true;
    else if (character === "$" && command[index + 1] === "(") return true;
  }
  return quote !== null || escaped;
}

function shellTokens(command) {
  const tokens = [];
  let token = "";
  let quote = null;
  let escaped = false;
  for (const character of command.trimStart()) {
    if (escaped) {
      token += character;
      escaped = false;
    } else if (character === "\\" && quote !== "'") {
      escaped = true;
    } else if (quote) {
      if (character === quote) quote = null;
      else token += character;
    } else if (character === "'" || character === '"') {
      quote = character;
    } else if (/\s/.test(character)) {
      if (token) {
        tokens.push(token);
        token = "";
        if (tokens.length === 2) break;
      }
    } else if (/[;&|<>]/.test(character)) {
      if (token) tokens.push(token);
      break;
    } else {
      token += character;
    }
  }
  if (token && tokens.length < 2) tokens.push(token);
  return tokens;
}

function shellQuote(value) {
  return `'${value.replaceAll("'", `'"'"'`)}'`;
}

function isBreatherHandler(handler, exactHookPaths = []) {
  return (
    isObject(handler) &&
    handler.type === "command" &&
    isBreatherCommand(handler.command, exactHookPaths)
  );
}

function formatMin(min) {
  if (min < 60) return `${min}m`;
  const h = Math.floor(min / 60);
  const m = min % 60;
  return m > 0 ? `${h}h ${m}m` : `${h}h`;
}

function platformMoveNoClobber(source, destination) {
  if (path.dirname(source) !== path.dirname(destination)) {
    throw new BreatherCliError("Safe moves must stay within one anchored directory.");
  }
  if (process.platform !== "darwin") {
    throw new BreatherCliError("Atomic no-clobber moves are not supported on this platform.");
  }

  // Node does not expose renameatx_np. The macOS system Perl runtime gives us
  // a tiny bridge to the kernel's atomic RENAME_EXCL operation. Plain `mv -n`
  // is not sufficient:
  // it checks and renames separately, and treats a directory target specially.
  const helper = [
    'my $from = "$ARGV[0]"',
    'my $to = "$ARGV[1]"',
    'my $result = syscall(488, -2, $from, -2, $to, 4)',
    'exit(0) if $result == 0',
    'exit(17) if $!{EEXIST}',
    'exit(1)',
  ].join("; ");
  const result = spawnSync(
    "/usr/bin/perl",
    ["-e", helper, "--", source, destination],
    {
      env: { LANG: "C", PATH: "/usr/bin:/bin" },
      stdio: "ignore",
    }
  );
  if (result.error) {
    throw new BreatherCliError(`Could not start the atomic move helper: ${result.error.message}.`, {
      cause: result.error,
    });
  }
  if (result.status === 17) return false;
  if (result.status !== 0) {
    throw new BreatherCliError(`Could not atomically move ${source} without overwriting another file.`);
  }
  try {
    fs.lstatSync(source);
  } catch (inspectError) {
    if (inspectError && inspectError.code === "ENOENT") {
      fs.lstatSync(destination);
      return true;
    }
    throw inspectError;
  }
  throw new BreatherCliError(`Atomic move helper left ${source} in place unexpectedly.`);
}

function createCli(options = {}) {
  const fileSystem = options.fs || fs;
  const homeDir = options.homeDir || os.homedir();
  const sourceHook = options.sourceHook || path.join(__dirname, "..", "hook", "hook.sh");
  const output = options.log || console.log;
  const outputError = options.error || console.error;
  const fetchStatus = options.fetch || globalThis.fetch;
  const now = options.now || Date.now;
  const randomBytes = options.randomBytes || crypto.randomBytes;
  const breatherDir = options.breatherDir || path.join(homeDir, ".breather");
  const hookFile = options.hookFile || path.join(breatherDir, "hook.sh");
  const authTokenFile = options.authTokenFile || path.join(breatherDir, "auth-token");
  const legacyHookFile = path.join(homeDir, ".vibe-break", "hook.sh");
  const recognizedHookPaths = [hookFile, legacyHookFile];
  const settingsFile = options.settingsFile || path.join(homeDir, ".claude", "settings.json");
  const moveNoClobber = options.moveNoClobber || platformMoveNoClobber;
  let uniqueSequence = 0;

  function log(message) {
    output(message);
  }

  function error(message) {
    outputError(message);
  }

  function readSettings() {
    recoverInterruptedSettingsWrite();
    let metadata;
    try {
      metadata = fileSystem.lstatSync(settingsFile);
    } catch (inspectError) {
      if (inspectError && inspectError.code === "ENOENT") {
        return { exists: false, raw: null, settings: {}, identity: null };
      }
      throw new BreatherCliError(
        `Could not inspect ${settingsFile}: ${inspectError.message}. No files were changed.`,
        { cause: inspectError }
      );
    }

    if (metadata.isSymbolicLink()) {
      throw new BreatherCliError(
        `${settingsFile} is a symbolic link. Refusing to modify it. No files were changed.`
      );
    }
    if (!metadata.isFile()) {
      throw new BreatherCliError(
        `${settingsFile} is not a regular file. Refusing to read or modify it. No files were changed.`
      );
    }

    let raw;
    try {
      raw = fileSystem.readFileSync(settingsFile);
    } catch (readError) {
      throw new BreatherCliError(
        `Could not read ${settingsFile}: ${readError.message}. No files were changed.`,
        { cause: readError }
      );
    }

    let text;
    try {
      text = new TextDecoder("utf-8", { fatal: true }).decode(raw);
    } catch (decodeError) {
      throw new BreatherCliError(
        `${settingsFile} is not valid UTF-8. No files were changed.`,
        { cause: decodeError }
      );
    }

    let settings;
    try {
      validateLosslessJson(text);
      settings = JSON.parse(text);
    } catch (parseError) {
      throw new BreatherCliError(
        `${settingsFile} is not valid JSON: ${parseError.message}. No files were changed.`,
        { cause: parseError }
      );
    }

    if (!isObject(settings)) {
      throw new BreatherCliError(
        `${settingsFile} top level must be a JSON object. No files were changed.`
      );
    }
    if (Object.hasOwn(settings, "hooks") && !isObject(settings.hooks)) {
      throw new BreatherCliError(
        `${settingsFile} hooks must be a JSON object. No files were changed.`
      );
    }
    if (settings.hooks) {
      for (const [eventName, groups] of Object.entries(settings.hooks)) {
        if (!Array.isArray(groups)) {
          throw new BreatherCliError(
            `${settingsFile} hooks.${eventName} must be an array. No files were changed.`
          );
        }
        for (const group of groups) {
          if (!isObject(group) || !Array.isArray(group.hooks)) {
            throw new BreatherCliError(
              `${settingsFile} hooks.${eventName} contains an invalid hook group. No files were changed.`
            );
          }
          if (group.hooks.some((handler) => !isValidHookHandler(handler))) {
            throw new BreatherCliError(
              `${settingsFile} hooks.${eventName} contains an invalid hook handler. No files were changed.`
            );
          }
          if (group.hooks.some((handler) =>
            hasAmbiguousBreatherCommand(handler, recognizedHookPaths)
          )) {
            throw new BreatherCliError(
              `${settingsFile} contains a compound Breather hook command that cannot be changed safely. No files were changed.`
            );
          }
        }
      }
    }

    return {
      exists: true,
      raw,
      settings,
      identity: {
        dev: metadata.dev,
        ino: metadata.ino,
        mode: metadata.mode & 0o7777,
      },
    };
  }

  function isValidHookHandler(handler) {
    if (!isObject(handler) || !isNonEmptyString(handler.type)) return false;
    switch (handler.type) {
      case "command":
        return isNonEmptyString(handler.command);
      case "http":
        return isNonEmptyString(handler.url);
      case "prompt":
      case "agent":
        return isNonEmptyString(handler.prompt);
      case "mcp_tool":
        return isNonEmptyString(handler.server) && isNonEmptyString(handler.tool);
      default:
        return false;
    }
  }

  function isNonEmptyString(value) {
    return typeof value === "string" && value.trim().length > 0;
  }

  function syncFile(filepath) {
    let descriptor;
    try {
      descriptor = fileSystem.openSync(filepath, "r");
      fileSystem.fsyncSync(descriptor);
    } finally {
      if (descriptor !== undefined) fileSystem.closeSync(descriptor);
    }
  }

  function syncDirectory(directory) {
    let descriptor;
    try {
      descriptor = fileSystem.openSync(directory, "r");
      fileSystem.fsyncSync(descriptor);
    } catch (syncError) {
      if (!syncError || !["EINVAL", "ENOTSUP", "EISDIR", "EBADF"].includes(syncError.code)) {
        throw syncError;
      }
    } finally {
      if (descriptor !== undefined) fileSystem.closeSync(descriptor);
    }
  }

  function nextTemporaryPath(filepath) {
    uniqueSequence += 1;
    return `${filepath}.tmp-${process.pid}-${now()}-${uniqueSequence}`;
  }

  function nextRecoveryPath() {
    uniqueSequence += 1;
    return `${settingsFile}.recovery-${process.pid}-${now()}-${uniqueSequence}`;
  }

  function nextBackupPath() {
    uniqueSequence += 1;
    return `${settingsFile}.bak.${now()}-${process.pid}-${uniqueSequence}`;
  }

  function moveAsideNoClobber(source, nextDestination, description) {
    for (let attempt = 0; attempt < 100; attempt += 1) {
      const destination = nextDestination();
      if (moveNoClobber(source, destination)) return destination;
    }
    throw new BreatherCliError(`Could not choose a unique ${description} name.`);
  }

  function recoveryFiles() {
    const directory = path.dirname(settingsFile);
    let names;
    try {
      names = fileSystem.readdirSync(directory);
    } catch (readError) {
      if (readError && readError.code === "ENOENT") return [];
      throw new BreatherCliError(
        `Could not inspect interrupted settings writes in ${directory}: ${readError.message}.`,
        { cause: readError }
      );
    }
    const prefix = `${path.basename(settingsFile)}.recovery-`;
    return names
      .filter((name) => {
        if (!name.startsWith(prefix)) return false;
        return /^\d+-\d+-\d+$/.test(name.slice(prefix.length));
      })
      .map((name) => path.join(directory, name));
  }

  function promoteRecoveryToBackup(recoveryPath) {
    const backupPath = moveAsideNoClobber(
      recoveryPath,
      nextBackupPath,
      "settings backup"
    );
    syncFile(backupPath);
    syncDirectory(path.dirname(settingsFile));
    return backupPath;
  }

  function validateRecoveryFile(recoveryPath) {
    const metadata = fileSystem.lstatSync(recoveryPath);
    if (metadata.isSymbolicLink() || !metadata.isFile()) {
      throw new BreatherCliError(
        `${recoveryPath} is not a regular recovery file. Refusing to guess which settings are safe.`
      );
    }
    return metadata;
  }

  function recoverInterruptedSettingsWrite() {
    const recoveries = recoveryFiles();
    if (recoveries.length === 0) return;
    for (const recoveryPath of recoveries) validateRecoveryFile(recoveryPath);

    let activeMetadata;
    try {
      activeMetadata = fileSystem.lstatSync(settingsFile);
    } catch (inspectError) {
      if (!inspectError || inspectError.code !== "ENOENT") throw inspectError;
    }

    if (activeMetadata && (activeMetadata.isSymbolicLink() || !activeMetadata.isFile())) {
      throw new BreatherCliError(
        `${settingsFile} is not a regular file. Refusing to recover or modify it.`
      );
    }

    if (!activeMetadata) {
      if (recoveries.length !== 1) {
        throw new BreatherCliError(
          `${settingsFile} is missing and multiple recovery files exist. Refusing to guess which one to restore.`
        );
      }
      try {
        fileSystem.linkSync(recoveries[0], settingsFile);
      } catch (linkError) {
        throw new BreatherCliError(
          `Could not safely restore ${settingsFile}: ${linkError.message}. The recovery file was preserved.`,
          { cause: linkError }
        );
      }
      syncFile(settingsFile);
      syncDirectory(path.dirname(settingsFile));
    }

    for (const recoveryPath of recoveries) promoteRecoveryToBackup(recoveryPath);
  }

  function assertSettingsUnchanged(expectedRaw, expectedIdentity) {
    let metadata;
    try {
      metadata = fileSystem.lstatSync(settingsFile);
    } catch (inspectError) {
      if (inspectError && inspectError.code === "ENOENT") {
        if (expectedRaw === null) return;
        throw new BreatherCliError(
          `${settingsFile} changed after it was read. Refusing to overwrite it.`
        );
      }
      throw new BreatherCliError(
        `Could not re-check ${settingsFile}: ${inspectError.message}. Refusing to overwrite it.`,
        { cause: inspectError }
      );
    }

    if (
      expectedRaw === null ||
      expectedIdentity === null ||
      metadata.isSymbolicLink() ||
      metadata.dev !== expectedIdentity.dev ||
      metadata.ino !== expectedIdentity.ino ||
      (metadata.mode & 0o7777) !== expectedIdentity.mode
    ) {
      throw new BreatherCliError(
        `${settingsFile} changed after it was read. Refusing to overwrite it.`
      );
    }

    let currentRaw;
    try {
      currentRaw = fileSystem.readFileSync(settingsFile);
    } catch (readError) {
      throw new BreatherCliError(
        `Could not re-check ${settingsFile}: ${readError.message}. Refusing to overwrite it.`,
        { cause: readError }
      );
    }
    if (!Buffer.isBuffer(currentRaw) || !currentRaw.equals(expectedRaw)) {
      throw new BreatherCliError(
        `${settingsFile} changed after it was read. Refusing to overwrite it.`
      );
    }
  }

  function metadataMatchesIdentity(metadata, identity) {
    return (
      identity !== null &&
      !metadata.isSymbolicLink() &&
      metadata.isFile() &&
      metadata.dev === identity.dev &&
      metadata.ino === identity.ino &&
      (metadata.mode & 0o7777) === identity.mode
    );
  }

  function breatherDirectoryIdentity(metadata) {
    return { dev: metadata.dev, ino: metadata.ino };
  }

  function inspectBreatherDirectory(createIfMissing) {
    let metadata;
    try {
      metadata = fileSystem.lstatSync(breatherDir);
    } catch (inspectError) {
      if (!inspectError || inspectError.code !== "ENOENT") {
        throw new BreatherCliError(`Could not inspect ${breatherDir}: ${inspectError.message}.`, {
          cause: inspectError,
        });
      }
      if (!createIfMissing) return null;
      try {
        fileSystem.mkdirSync(breatherDir, { mode: 0o700 });
      } catch (createError) {
        if (!createError || createError.code !== "EEXIST") {
          throw new BreatherCliError(`Could not create ${breatherDir}: ${createError.message}.`, {
            cause: createError,
          });
        }
      }
      metadata = fileSystem.lstatSync(breatherDir);
    }
    if (metadata.isSymbolicLink() || !metadata.isDirectory()) {
      throw new BreatherCliError(
        `${breatherDir} must be a real directory, not a symbolic link or another file type. Refusing to continue.`
      );
    }
    return breatherDirectoryIdentity(metadata);
  }

  function assertBreatherDirectoryUnchanged(expectedIdentity) {
    let metadata;
    try {
      metadata = fileSystem.lstatSync(breatherDir);
    } catch (inspectError) {
      if (inspectError && inspectError.code === "ENOENT" && expectedIdentity === null) return;
      throw new BreatherCliError(
        `${breatherDir} changed during the operation. Refusing to touch the hook file.`,
        { cause: inspectError }
      );
    }
    if (
      expectedIdentity === null ||
      metadata.isSymbolicLink() ||
      !metadata.isDirectory() ||
      metadata.dev !== expectedIdentity.dev ||
      metadata.ino !== expectedIdentity.ino
    ) {
      throw new BreatherCliError(
        `${breatherDir} changed during the operation. Refusing to touch the hook file.`
      );
    }
  }

  function restoreRecoveryWithoutOverwrite(recoveryPath) {
    try {
      fileSystem.linkSync(recoveryPath, settingsFile);
      syncFile(settingsFile);
      syncDirectory(path.dirname(settingsFile));
      promoteRecoveryToBackup(recoveryPath);
      return true;
    } catch (restoreError) {
      if (restoreError && restoreError.code === "EEXIST") return false;
      throw restoreError;
    }
  }

  function writeSettings(settings, expectedRaw, expectedIdentity) {
    const contents = `${JSON.stringify(settings, null, 2)}\n`;
    const mode = expectedIdentity ? expectedIdentity.mode : 0o600;
    const directory = path.dirname(settingsFile);
    fileSystem.mkdirSync(directory, { recursive: true });
    const temporaryPath = nextTemporaryPath(settingsFile);
    let descriptor;
    let recoveryPath;
    try {
      descriptor = fileSystem.openSync(temporaryPath, "wx", mode);
      fileSystem.writeFileSync(descriptor, contents);
      fileSystem.fchmodSync(descriptor, mode);
      fileSystem.fsyncSync(descriptor);
      fileSystem.closeSync(descriptor);
      descriptor = undefined;

      assertSettingsUnchanged(expectedRaw, expectedIdentity);
      if (expectedRaw !== null) {
        recoveryPath = moveAsideNoClobber(
          settingsFile,
          nextRecoveryPath,
          "settings recovery"
        );
        syncDirectory(directory);
        const recoveryMetadata = validateRecoveryFile(recoveryPath);
        const recoveryRaw = fileSystem.readFileSync(recoveryPath);
        if (
          !metadataMatchesIdentity(recoveryMetadata, expectedIdentity) ||
          !Buffer.isBuffer(recoveryRaw) ||
          !recoveryRaw.equals(expectedRaw)
        ) {
          restoreRecoveryWithoutOverwrite(recoveryPath);
          throw new BreatherCliError(
            `${settingsFile} changed while it was being moved aside into a recovery copy. The changed file was preserved.`
          );
        }
      }

      try {
        fileSystem.linkSync(temporaryPath, settingsFile);
      } catch (linkError) {
        if (recoveryPath) restoreRecoveryWithoutOverwrite(recoveryPath);
        if (linkError && linkError.code === "EEXIST") {
          throw new BreatherCliError(
            `${settingsFile} was recreated by another process. It was not overwritten.`
          );
        }
        throw linkError;
      }
      syncFile(settingsFile);
      syncDirectory(directory);
      if (recoveryPath) promoteRecoveryToBackup(recoveryPath);
      fileSystem.rmSync(temporaryPath);
      syncDirectory(directory);
    } catch (writeError) {
      if (descriptor !== undefined) {
        try {
          fileSystem.closeSync(descriptor);
        } catch {}
      }
      try {
        fileSystem.rmSync(temporaryPath, { force: true });
      } catch {}
      throw new BreatherCliError(`Could not atomically write ${settingsFile}: ${writeError.message}.`, {
        cause: writeError,
      });
    }
  }

  function hookIdentity(metadata) {
    return {
      dev: metadata.dev,
      ino: metadata.ino,
      mode: metadata.mode & 0o7777,
    };
  }

  function knownHookContents(currentContents) {
    const known = [currentContents];
    for (const filename of [
      "hook.legacy.sh",
      "hook.legacy-p0.sh",
      "hook.legacy-pre-auth.sh",
      "hook.legacy-auth-v1.sh",
      "hook.legacy-auth-v2.sh",
    ]) {
      try {
        known.push(fileSystem.readFileSync(path.join(__dirname, "..", "hook", filename)));
      } catch {}
    }
    return known;
  }

  function inspectKnownHookFile(filepath, currentContents, allowMissing = false) {
    let metadata;
    try {
      metadata = fileSystem.lstatSync(filepath);
    } catch (inspectError) {
      if (allowMissing && inspectError && inspectError.code === "ENOENT") {
        return { exists: false, raw: null, identity: null };
      }
      throw inspectError;
    }
    if (metadata.isSymbolicLink() || !metadata.isFile()) {
      throw new BreatherCliError(`${filepath} is not a regular Breather hook file.`);
    }
    const raw = fileSystem.readFileSync(filepath);
    const currentMetadata = fileSystem.lstatSync(filepath);
    const identity = hookIdentity(metadata);
    if (!metadataMatchesIdentity(currentMetadata, identity)) {
      throw new BreatherCliError(`${filepath} changed while it was being inspected.`);
    }
    if (!knownHookContents(currentContents).some((bytes) => Buffer.isBuffer(bytes) && bytes.equals(raw))) {
      throw new BreatherCliError(`${filepath} is not a known Breather hook.`);
    }
    return { exists: true, raw, identity };
  }

  function nextHookRecoveryPath() {
    uniqueSequence += 1;
    return `${hookFile}.recovery-${process.pid}-${now()}-${uniqueSequence}`;
  }

  function hookRecoveryFiles() {
    const directory = path.dirname(hookFile);
    let names;
    try {
      names = fileSystem.readdirSync(directory);
    } catch (readError) {
      if (readError && readError.code === "ENOENT") return [];
      throw readError;
    }
    const prefix = `${path.basename(hookFile)}.recovery-`;
    return names
      .filter((name) => name.startsWith(prefix) && /^\d+-\d+-\d+$/.test(name.slice(prefix.length)))
      .map((name) => path.join(directory, name));
  }

  function inspectHookRecoveries(currentContents) {
    return hookRecoveryFiles().map((recoveryPath) => ({
      path: recoveryPath,
      state: inspectKnownHookFile(recoveryPath, currentContents),
    }));
  }

  function restoreHookRecoveryWithoutOverwrite(recoveryPath) {
    try {
      fileSystem.linkSync(recoveryPath, hookFile);
      syncFile(hookFile);
      syncDirectory(path.dirname(hookFile));
      return true;
    } catch (restoreError) {
      if (restoreError && restoreError.code === "EEXIST") return false;
      throw restoreError;
    }
  }

  function recoverInterruptedHookWrite(currentContents) {
    const recoveries = inspectHookRecoveries(currentContents);
    if (recoveries.length === 0) return;
    const active = inspectKnownHookFile(hookFile, currentContents, true);
    if (!active.exists) {
      if (recoveries.length !== 1) {
        throw new BreatherCliError(
          `${hookFile} is missing and multiple hook recovery files exist. Refusing to guess which one to restore.`
        );
      }
      try {
        fileSystem.linkSync(recoveries[0].path, hookFile);
      } catch (linkError) {
        throw new BreatherCliError(
          `Could not safely restore ${hookFile}. The recovery file was preserved.`,
          { cause: linkError }
        );
      }
      syncFile(hookFile);
      syncDirectory(path.dirname(hookFile));
    }
  }

  function createStagedFile(filepath, contents, mode) {
    let temporaryPath;
    let descriptor;
    for (let attempt = 0; attempt < 100; attempt += 1) {
      temporaryPath = nextTemporaryPath(filepath);
      try {
        descriptor = fileSystem.openSync(temporaryPath, "wx", mode);
        break;
      } catch (openError) {
        if (!openError || openError.code !== "EEXIST") throw openError;
      }
    }
    if (descriptor === undefined) {
      throw new BreatherCliError(`Could not allocate a temporary file for ${filepath}.`);
    }
    try {
      fileSystem.writeFileSync(descriptor, contents);
      fileSystem.fchmodSync(descriptor, mode);
      fileSystem.fsyncSync(descriptor);
      fileSystem.closeSync(descriptor);
      return temporaryPath;
    } catch (writeError) {
      try {
        fileSystem.closeSync(descriptor);
      } catch {}
      try {
        fileSystem.rmSync(temporaryPath, { force: true });
      } catch {}
      throw writeError;
    }
  }

  function inspectAuthToken(allowMissing = false) {
    let pathMetadata;
    try {
      pathMetadata = fileSystem.lstatSync(authTokenFile);
    } catch (inspectError) {
      if (allowMissing && inspectError && inspectError.code === "ENOENT") {
        return { exists: false, token: null };
      }
      throw new BreatherCliError(
        `Could not inspect the Breather authentication token: ${inspectError.message}.`,
        { cause: inspectError }
      );
    }
    if (pathMetadata.isSymbolicLink()) {
      throw new BreatherCliError(
        "The Breather authentication token is a symbolic link. Refusing to use it."
      );
    }
    if (!pathMetadata.isFile()) {
      throw new BreatherCliError(
        "The Breather authentication token is not a regular file. Refusing to use it."
      );
    }

    let descriptor;
    try {
      descriptor = fileSystem.openSync(
        authTokenFile,
        fs.constants.O_RDONLY | fs.constants.O_NONBLOCK | fs.constants.O_NOFOLLOW
      );
      const metadata = fileSystem.fstatSync(descriptor);
      if (
        !metadata.isFile() ||
        metadata.dev !== pathMetadata.dev ||
        metadata.ino !== pathMetadata.ino
      ) {
        throw new BreatherCliError(
          "The Breather authentication token changed while it was being opened."
        );
      }
      if ((metadata.mode & 0o7777) !== 0o600) {
        throw new BreatherCliError(
          "The Breather authentication token must have private 0600 permissions."
        );
      }
      if (typeof process.geteuid === "function" && metadata.uid !== process.geteuid()) {
        throw new BreatherCliError(
          "The Breather authentication token is not owned by the current user."
        );
      }
      if (metadata.size !== 65) {
        throw new BreatherCliError("The Breather authentication token has an invalid format.");
      }
      const raw = fileSystem.readFileSync(descriptor);
      const encoded = Buffer.isBuffer(raw) ? raw.toString("ascii") : "";
      if (!/^[0-9a-f]{64}\n$/.test(encoded)) {
        throw new BreatherCliError("The Breather authentication token has an invalid format.");
      }
      return { exists: true, token: encoded.slice(0, -1) };
    } catch (readError) {
      if (readError instanceof BreatherCliError) throw readError;
      throw new BreatherCliError(
        `Could not read the Breather authentication token safely: ${readError.message}.`,
        { cause: readError }
      );
    } finally {
      if (descriptor !== undefined) {
        try {
          fileSystem.closeSync(descriptor);
        } catch {}
      }
    }
  }

  function ensureAuthToken(directoryIdentity) {
    assertBreatherDirectoryUnchanged(directoryIdentity);
    const existing = inspectAuthToken(true);
    if (existing.exists) return existing.token;

    let secret;
    try {
      secret = randomBytes(32);
    } catch (randomError) {
      throw new BreatherCliError("Could not generate a secure Breather authentication token.", {
        cause: randomError,
      });
    }
    if (!Buffer.isBuffer(secret) || secret.length !== 32) {
      throw new BreatherCliError("Could not generate a secure Breather authentication token.");
    }
    const encoded = secret.toString("hex");
    let temporaryPath;
    try {
      temporaryPath = createStagedFile(authTokenFile, `${encoded}\n`, 0o600);
      assertBreatherDirectoryUnchanged(directoryIdentity);
      try {
        fileSystem.linkSync(temporaryPath, authTokenFile);
      } catch (linkError) {
        if (linkError && linkError.code === "EEXIST") {
          fileSystem.rmSync(temporaryPath, { force: true });
          temporaryPath = undefined;
          return inspectAuthToken().token;
        }
        throw linkError;
      }
      syncFile(authTokenFile);
      syncDirectory(path.dirname(authTokenFile));
      fileSystem.unlinkSync(temporaryPath);
      temporaryPath = undefined;
      syncDirectory(path.dirname(authTokenFile));
      return encoded;
    } catch (writeError) {
      if (temporaryPath) {
        try {
          fileSystem.rmSync(temporaryPath, { force: true });
        } catch {}
      }
      if (writeError instanceof BreatherCliError) throw writeError;
      throw new BreatherCliError(
        `Could not create the private Breather authentication token: ${writeError.message}.`,
        { cause: writeError }
      );
    }
  }

  function installHook(contents, directoryIdentity) {
    let temporaryPath;
    let recovery;
    try {
      assertBreatherDirectoryUnchanged(directoryIdentity);
      recoverInterruptedHookWrite(contents);
      const existing = inspectKnownHookFile(hookFile, contents, true);
      if (
        existing.exists &&
        existing.raw.equals(contents) &&
        (existing.identity.mode & 0o777) === 0o755
      ) {
        return;
      }
      temporaryPath = createStagedFile(hookFile, contents, 0o755);
      if (existing.exists) {
        const recoveryPath = moveAsideNoClobber(
          hookFile,
          nextHookRecoveryPath,
          "hook recovery"
        );
        syncDirectory(path.dirname(hookFile));
        try {
          recovery = {
            path: recoveryPath,
            state: inspectKnownHookFile(recoveryPath, contents),
          };
        } catch (inspectError) {
          restoreHookRecoveryWithoutOverwrite(recoveryPath);
          throw inspectError;
        }
        if (
          !metadataMatchesIdentity(
            fileSystem.lstatSync(recoveryPath),
            existing.identity
          ) ||
          !recovery.state.raw.equals(existing.raw)
        ) {
          throw new BreatherCliError(
            `${hookFile} changed while its recovery copy was being created. It was not overwritten.`
          );
        }
      }

      try {
        fileSystem.linkSync(temporaryPath, hookFile);
      } catch (linkError) {
        if (recovery) restoreHookRecoveryWithoutOverwrite(recovery.path);
        if (linkError && linkError.code === "EEXIST") {
          throw new BreatherCliError(
            `${hookFile} was created by another process. It was not overwritten.`
          );
        }
        throw linkError;
      }
      syncFile(hookFile);
      syncDirectory(path.dirname(hookFile));
      fileSystem.unlinkSync(temporaryPath);
      temporaryPath = undefined;
      syncDirectory(path.dirname(hookFile));
    } catch (writeError) {
      if (temporaryPath) {
        try {
          fileSystem.rmSync(temporaryPath, { force: true });
        } catch {}
      }
      throw new BreatherCliError(`Could not install ${hookFile}: ${writeError.message}.`, {
        cause: writeError,
      });
    }
  }

  function cleanGroup(group, replacementHandler) {
    if (!isObject(group) || !Array.isArray(group.hooks)) {
      return { group, matched: false, inserted: false };
    }

    let matched = false;
    let inserted = false;
    const handlers = [];
    for (const handler of group.hooks) {
      if (!isBreatherHandler(handler, recognizedHookPaths)) {
        handlers.push(handler);
        continue;
      }
      matched = true;
      if (replacementHandler && !inserted) {
        handlers.push(replacementHandler);
        inserted = true;
      }
    }

    if (!matched) return { group, matched: false, inserted: false };
    return { group: { ...group, hooks: handlers }, matched: true, inserted };
  }

  function normalizeForInit(settings) {
    const before = JSON.stringify(settings);
    const canonicalHandler = { type: "command", command: shellQuote(hookFile), timeout: 1 };
    const canonicalEvents = ["UserPromptSubmit", "Stop"];
    const hooks = settings.hooks || {};
    const canonicalGroups = new Map(canonicalEvents.map((eventName) => [eventName, null]));

    for (const [eventName, groups] of Object.entries(hooks)) {
      if (!Array.isArray(groups)) continue;
      const nextGroups = [];

      for (const group of groups) {
        const cleaned = cleanGroup(group, null);
        if (
          cleaned.matched &&
          canonicalGroups.has(eventName) &&
          cleaned.group.hooks.length === 0 &&
          canonicalGroups.get(eventName) === null
        ) {
          const canonicalGroup = {
            ...cleaned.group,
            matcher: "",
            hooks: [canonicalHandler],
          };
          canonicalGroups.set(eventName, canonicalGroup);
          nextGroups.push(canonicalGroup);
          continue;
        }
        if (
          !cleaned.matched ||
          cleaned.group.hooks.length > 0 ||
          Object.keys(cleaned.group).some((key) => !["matcher", "hooks"].includes(key))
        ) {
          nextGroups.push(cleaned.group);
        }
      }

      if (nextGroups.length !== groups.length || nextGroups.some((group, index) => group !== groups[index])) {
        hooks[eventName] = nextGroups;
      }
    }

    for (const eventName of canonicalEvents) {
      if (!Array.isArray(hooks[eventName])) hooks[eventName] = [];
      if (canonicalGroups.get(eventName) === null) {
        hooks[eventName].push({ matcher: "", hooks: [canonicalHandler] });
      }
    }
    settings.hooks = hooks;
    return JSON.stringify(settings) !== before;
  }

  function normalizeForUninstall(settings) {
    if (!settings.hooks) return false;
    const hooks = settings.hooks;
    let changed = false;

    for (const [eventName, groups] of Object.entries(hooks)) {
      if (!Array.isArray(groups)) continue;
      const nextGroups = [];

      for (const group of groups) {
        const cleaned = cleanGroup(group, null);
        if (cleaned.matched) changed = true;
        if (
          !cleaned.matched ||
          cleaned.group.hooks.length > 0 ||
          Object.keys(cleaned.group).some((key) => !["matcher", "hooks"].includes(key))
        ) nextGroups.push(cleaned.group);
      }

      if (nextGroups.length === 0 && groups.length > 0 && nextGroups.length !== groups.length) {
        delete hooks[eventName];
      } else if (
        nextGroups.length !== groups.length ||
        nextGroups.some((group, index) => group !== groups[index])
      ) {
        hooks[eventName] = nextGroups;
      }
    }

    if (changed && Object.keys(hooks).length === 0) delete settings.hooks;
    return changed;
  }

  function init() {
    log("");
    log("  Breather: setting up...");
    log("");

    const directoryIdentity = inspectBreatherDirectory(true);
    const settingsState = readSettings();
    const settingsChanged = normalizeForInit(settingsState.settings);

    let hookContents;
    try {
      hookContents = fileSystem.readFileSync(sourceHook);
    } catch (readError) {
      throw new BreatherCliError(`Could not read the bundled hook ${sourceHook}: ${readError.message}.`, {
        cause: readError,
      });
    }

    preflightHookOnly("init");
    ensureAuthToken(directoryIdentity);
    installHook(hookContents, directoryIdentity);
    assertBreatherDirectoryUnchanged(directoryIdentity);
    log("  ✓ Installed hook to ~/.breather/hook.sh");

    if (settingsChanged) {
      writeSettings(settingsState.settings, settingsState.raw, settingsState.identity);
      log("  ✓ Registered send and response hooks in ~/.claude/settings.json");
    } else {
      log("  · Send and response hooks already registered (settings unchanged).");
    }

    log("");
    log("  All set! Make sure the Breather app is running.");
    log("  The hooks record when you send a prompt and when Claude finishes.");
    log("");
    log("  Commands:");
    log("    breather status      check connection to the app");
    log("    breather uninstall   remove hook");
    log("");
  }

  function initSettingsOnly() {
    const settingsState = readSettings();
    if (normalizeForInit(settingsState.settings)) {
      writeSettings(settingsState.settings, settingsState.raw, settingsState.identity);
    }
  }

  function installHookOnly() {
    const directoryIdentity = inspectBreatherDirectory(false);
    if (directoryIdentity === null) {
      throw new BreatherCliError("The anchored Breather directory is missing.");
    }
    ensureAuthToken(directoryIdentity);
    installHook(fileSystem.readFileSync(sourceHook), directoryIdentity);
  }

  function preflightHookOnly(action) {
    const directoryIdentity = inspectBreatherDirectory(action === "init");
    if (directoryIdentity === null) return;
    assertBreatherDirectoryUnchanged(directoryIdentity);
    if (action === "init") inspectAuthToken(true);
    const contents = fileSystem.readFileSync(sourceHook);
    const active = inspectKnownHookFile(hookFile, contents, true);
    const recoveries = inspectHookRecoveries(contents);
    if (!active.exists && recoveries.length > 1) {
      throw new BreatherCliError(
        `${hookFile} is missing and multiple hook recovery files exist. Refusing to guess which one to restore.`
      );
    }
  }

  function preflightSettingsOnly() {
    readSettings();
  }

  async function status() {
    log("");
    try {
      const token = inspectAuthToken().token;
      const sentAt = Math.floor(now() / 1000);
      const nonceBytes = randomBytes(16);
      if (!Buffer.isBuffer(nonceBytes) || nonceBytes.length !== 16) {
        throw new BreatherCliError("Could not generate a secure status request nonce.");
      }
      const nonce = nonceBytes.toString("hex");
      const authBody = `{"v":1,"sent_at":${sentAt},"nonce":"${nonce}"}`;
      const signingKey = Buffer.from(token, "hex");
      let signature;
      try {
        signature = crypto
          .createHmac("sha256", signingKey)
          .update(
            Buffer.concat([
              Buffer.from("breather-http-auth-v1\0GET\0/status\0", "utf8"),
              Buffer.from(authBody, "utf8"),
            ])
          )
          .digest("hex");
      } finally {
        signingKey.fill(0);
      }
      const response = await fetchStatus("http://127.0.0.1:17422/status", {
        headers: {
          "X-Breather-Auth-Version": "1",
          "X-Breather-Sent-At": String(sentAt),
          "X-Breather-Nonce": nonce,
          "X-Breather-Signature": signature,
        },
      });
      if (response.ok === false) throw new BreatherCliError("The app rejected the status request.");
      const data = await response.json();
      if (data.active === false) {
        log("  🟢 App is running. No active session.");
      } else {
        log("  🟢 App is running.");
        log(`     Session: ${formatMin(data.duration_minutes)}, ${data.interaction_count} interactions`);
        log(`     Today:   ${formatMin(data.today_total_minutes)}`);
      }
    } catch {
      log("  App is not running. Start the Breather app first.");
    }
    log("");
  }

  function removeInstalledHook(directoryIdentity) {
    assertBreatherDirectoryUnchanged(directoryIdentity);
    if (directoryIdentity === null) return false;
    const contents = fileSystem.readFileSync(sourceHook);
    try {
      const existing = inspectKnownHookFile(hookFile, contents, true);
      if (!existing.exists) return false;
      const recoveryPath = moveAsideNoClobber(
        hookFile,
        nextHookRecoveryPath,
        "hook recovery"
      );
      syncDirectory(path.dirname(hookFile));
      let recovery;
      try {
        recovery = {
          path: recoveryPath,
          state: inspectKnownHookFile(recoveryPath, contents),
        };
      } catch (inspectError) {
        restoreHookRecoveryWithoutOverwrite(recoveryPath);
        throw inspectError;
      }
      if (
        !metadataMatchesIdentity(fileSystem.lstatSync(recoveryPath), existing.identity) ||
        !recovery.state.raw.equals(existing.raw)
      ) {
        throw new BreatherCliError(
          `${hookFile} changed while its recovery copy was being created. It was not deleted.`
        );
      }
    } catch (unlinkError) {
      if (!unlinkError || unlinkError.code !== "ENOENT") {
        throw new BreatherCliError(`Could not remove ${hookFile}: ${unlinkError.message}.`, {
          cause: unlinkError,
        });
      }
    }

    return true;
  }

  function uninstall() {
    log("");
    log("  Removing Breather hook...");

    const directoryIdentity = inspectBreatherDirectory(false);
    const settingsState = readSettings();
    preflightHookOnly("uninstall");
    const settingsChanged = normalizeForUninstall(settingsState.settings);
    if (settingsChanged && settingsState.exists) {
      writeSettings(settingsState.settings, settingsState.raw, settingsState.identity);
      log("  ✓ Removed Breather handlers from settings.");
    }

    if (removeInstalledHook(directoryIdentity)) log("  ✓ Removed ~/.breather/hook.sh");

    log("");
    log("  Hook removed. Breather state and history were preserved.");
    log("");
  }

  function uninstallSettingsOnly() {
    const settingsState = readSettings();
    if (normalizeForUninstall(settingsState.settings) && settingsState.exists) {
      writeSettings(settingsState.settings, settingsState.raw, settingsState.identity);
    }
  }

  function removeHookOnly() {
    const directoryIdentity = inspectBreatherDirectory(false);
    return removeInstalledHook(directoryIdentity);
  }

  function usage() {
    log("");
    log("  Breather");
    log("");
    log("  Usage:");
    log("    breather init        install Claude Code hook");
    log("    breather status      check app connection");
    log("    breather uninstall   remove hook");
    log("");
  }

  return {
    paths: { homeDir, breatherDir, hookFile, authTokenFile, settingsFile, sourceHook },
    init,
    initSettingsOnly,
    installHookOnly,
    preflightHookOnly,
    preflightSettingsOnly,
    status,
    uninstall,
    uninstallSettingsOnly,
    removeHookOnly,
    usage,
    error,
  };
}

async function main(argv = process.argv.slice(2), options = {}) {
  const cli = createCli(options);
  try {
    switch (argv[0]) {
      case "init":
        if (Object.keys(options).length === 0) secureCliMutation("init");
        else cli.init();
        break;
      case "status":
        await cli.status();
        break;
      case "uninstall":
        if (Object.keys(options).length === 0) secureCliMutation("uninstall");
        else cli.uninstall();
        break;
      default:
        cli.usage();
        break;
    }
    return 0;
  } catch (commandError) {
    cli.error("");
    cli.error(`  Breather error: ${commandError.message}`);
    cli.error("");
    return 1;
  }
}

function ensureRealDirectory(directory) {
  try {
    const metadata = fs.lstatSync(directory);
    if (metadata.isSymbolicLink() || !metadata.isDirectory()) {
      throw new BreatherCliError(`${directory} must be a real directory.`);
    }
    return metadata;
  } catch (error) {
    if (!error || error.code !== "ENOENT") throw error;
    fs.mkdirSync(directory, { mode: 0o700 });
    const metadata = fs.lstatSync(directory);
    if (metadata.isSymbolicLink() || !metadata.isDirectory()) {
      throw new BreatherCliError(`${directory} must be a real directory.`);
    }
    return metadata;
  }
}

function runAnchoredWorker(directory, request) {
  ensureRealDirectory(directory);
  const metadata = fs.lstatSync(directory, { bigint: true });
  const result = spawnSync(process.execPath, [__filename, "__breather_worker"], {
    cwd: directory,
    input: JSON.stringify({
      ...request,
      directoryIdentity: { dev: metadata.dev.toString(), ino: metadata.ino.toString() },
    }),
    encoding: "utf8",
  });
  if (result.status !== 0) {
    throw new BreatherCliError((result.stderr || "secure worker failed").trim());
  }
}

function secureCliMutation(action) {
  if (process.platform !== "darwin") {
    throw new BreatherCliError("Safe hook installation is not supported on this platform.");
  }
  const homeDir = os.homedir();
  const claudeDir = path.join(homeDir, ".claude");
  const breatherDir = path.join(homeDir, ".breather");
  const hookFile = path.join(breatherDir, "hook.sh");
  const sourceHook = path.join(__dirname, "..", "hook", "hook.sh");
  if (action === "init") {
    runAnchoredWorker(breatherDir, { action: "hook-preflight-init", homeDir, hookFile, sourceHook });
    runAnchoredWorker(claudeDir, { action: "settings-preflight-init", homeDir, hookFile, sourceHook });
    runAnchoredWorker(breatherDir, { action: "hook-init", homeDir, hookFile, sourceHook });
    runAnchoredWorker(claudeDir, { action: "settings-init", homeDir, hookFile, sourceHook });
    console.log("\n  Breather hook installed safely.\n");
  } else {
    if (fs.existsSync(breatherDir)) {
      runAnchoredWorker(breatherDir, { action: "hook-preflight-uninstall", homeDir, hookFile, sourceHook });
    }
    runAnchoredWorker(claudeDir, { action: "settings-uninstall", homeDir, hookFile, sourceHook });
    if (fs.existsSync(breatherDir)) {
      runAnchoredWorker(breatherDir, { action: "hook-uninstall", homeDir, hookFile, sourceHook });
    }
    console.log("\n  Breather hook removed. History was preserved.\n");
  }
}

function runInternalWorker() {
  try {
    const request = JSON.parse(fs.readFileSync(0, "utf8"));
    const metadata = fs.statSync(".", { bigint: true });
    if (
      metadata.dev.toString() !== request.directoryIdentity.dev ||
      metadata.ino.toString() !== request.directoryIdentity.ino ||
      !metadata.isDirectory()
    ) {
      throw new BreatherCliError("Anchored directory identity did not match.");
    }
    if (
      process.env.BREATHER_TEST_PAUSE_ACTION === request.action &&
      process.env.BREATHER_TEST_READY_FILE &&
      process.env.BREATHER_TEST_CONTINUE_FILE
    ) {
      fs.writeFileSync(process.env.BREATHER_TEST_READY_FILE, "ready\n");
      while (!fs.existsSync(process.env.BREATHER_TEST_CONTINUE_FILE)) {
        Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 10);
      }
    }
    const common = {
      homeDir: request.homeDir,
      sourceHook: request.sourceHook,
      log: () => {},
      error: () => {},
    };
    if (request.action.startsWith("settings-")) {
      const worker = createCli({ ...common, settingsFile: "settings.json" });
      if (request.action === "settings-init") worker.initSettingsOnly();
      else if (request.action === "settings-uninstall") worker.uninstallSettingsOnly();
      else worker.preflightSettingsOnly();
    } else {
      const worker = createCli({ ...common, breatherDir: ".", hookFile: "hook.sh" });
      if (request.action === "hook-init") worker.installHookOnly();
      else if (request.action === "hook-uninstall") worker.removeHookOnly();
      else worker.preflightHookOnly(request.action.endsWith("init") ? "init" : "uninstall");
    }
    return 0;
  } catch (error) {
    process.stderr.write(`${error.message}\n`);
    return 1;
  }
}

function init(options) {
  return options === undefined ? secureCliMutation("init") : createCli(options).init();
}

function status(options) {
  return createCli(options).status();
}

function uninstall(options) {
  return options === undefined ? secureCliMutation("uninstall") : createCli(options).uninstall();
}

module.exports = {
  BreatherCliError,
  createCli,
  formatMin,
  init,
  isBreatherCommand,
  main,
  status,
  uninstall,
};

if (require.main === module) {
  if (process.argv[2] === "__breather_worker") {
    process.exitCode = runInternalWorker();
  } else {
    main().then((exitCode) => {
      process.exitCode = exitCode;
    });
  }
}
