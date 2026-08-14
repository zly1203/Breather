const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { execFileSync, spawnSync } = require("node:child_process");
const test = require("node:test");

const projectRoot = path.join(__dirname, "..");

test("the local package tarball contains a working, data-safe CLI", () => {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "breather-package-test-"));
  const packDir = path.join(tempDir, "pack");
  const homeDir = path.join(tempDir, "home");
  fs.mkdirSync(packDir);
  fs.mkdirSync(path.join(homeDir, ".claude"), { recursive: true });
  fs.mkdirSync(path.join(homeDir, ".breather"), { recursive: true });
  fs.writeFileSync(
    path.join(homeDir, ".breather", "state.json"),
    '{"important":"history"}\n'
  );

  try {
    const packageEnv = {
      ...process.env,
      HOME: homeDir,
      npm_config_cache: path.join(tempDir, "npm-cache"),
    };
    const packed = JSON.parse(
      execFileSync(
        "npm",
        ["pack", "--json", "--ignore-scripts", "--pack-destination", packDir],
        { cwd: projectRoot, encoding: "utf8", env: packageEnv }
      )
    )[0];

    assert.equal(packed.name, "breather-claude-code");
    const packedHook = packed.files.find((file) => file.path === "hook/hook.sh");
    assert.ok(packedHook, "hook/hook.sh must be included in the package");
    assert.equal(packedHook.mode, 0o755, "the packaged hook must stay executable");

    const tarball = path.join(packDir, packed.filename);
    execFileSync("tar", ["-xzf", tarball, "-C", tempDir]);

    const cli = path.join(tempDir, "package", "bin", "breather.js");
    const env = { ...process.env, HOME: homeDir };
    const install = spawnSync(process.execPath, [cli, "init"], {
      encoding: "utf8",
      env,
    });
    assert.equal(install.status, 0, install.stderr || install.stdout);

    const installedHook = path.join(homeDir, ".breather", "hook.sh");
    assert.equal(
      fs.readFileSync(installedHook, "utf8"),
      fs.readFileSync(path.join(tempDir, "package", "hook", "hook.sh"), "utf8")
    );
    const settings = JSON.parse(
      fs.readFileSync(path.join(homeDir, ".claude", "settings.json"), "utf8")
    );
    assert.equal(settings.hooks.Stop.length, 1);
    assert.equal(settings.hooks.UserPromptSubmit.length, 1);
    assert.equal(settings.hooks.Stop[0].hooks[0].timeout, 1);
    assert.equal(settings.hooks.UserPromptSubmit[0].hooks[0].timeout, 1);
    assert.equal(settings.hooks.PostToolUse, undefined);

    const uninstall = spawnSync(process.execPath, [cli, "uninstall"], {
      encoding: "utf8",
      env,
    });
    assert.equal(uninstall.status, 0, uninstall.stderr || uninstall.stdout);
    assert.equal(fs.existsSync(installedHook), false);
    assert.equal(
      fs.readFileSync(path.join(homeDir, ".breather", "state.json"), "utf8"),
      '{"important":"history"}\n'
    );
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});
