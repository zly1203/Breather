# Breather support

## Supported systems

The 0.2.x line targets:

- Intel Macs on macOS 10.15 Catalina or later;
- Apple silicon Macs on macOS 11 Big Sur or later;
- local Codex releases that provide UserPromptSubmit, Stop, Interrupt, and
  SessionEnd hooks and user hook review.

The release candidate is built as one universal macOS application. Other
operating systems and cloud-orchestrated tasks are not covered. The current
desktop development build connects only to Codex and never installs Claude hooks.

The December development snapshot has not passed a fresh signed universal
build or live Codex acceptance. Automatic turns can affect interaction counts.
Interrupt and SessionEnd close matching activity without reminders; missing
ending events remain bounded by the 30-minute safety cap. Treat displayed time
as estimated tool activity, not human attention.

## Before reporting a problem

1. Open Breather from the menu bar and check its monitoring status.
2. If you see **Connect Codex**, click it for instructions. **Ready to start**
   means the connection is working and monitoring is still off. Click
   **Start monitoring** to begin, or **Resume monitoring** if paused.
3. Check the Codex connection, last-signal, and local-storage rows under **Help**.
4. If setup needs review, open **Codex → Settings → Hooks**, review Breather,
   then send a message in a local task (CLI: `/hooks`). Hooks must be reviewed
   again after relevant changes; Breather never changes trust for you.
   If Codex says **No hooks found**, use **List empty?** in Breather's first-start
   guide (or **Help → Open Codex project**) to choose an existing local project.
   Reopen Codex's Hooks settings or reload its list, then review Breather.
   Opening a project neither approves hooks nor sends a message. If you cancel
   the folder picker, **Connect Codex** opens the guide again.
   Use **Repair Codex setup** for a reported setup error.
5. Use **Send test notification** if activity is recorded but reminders never
   appear. macOS notification permission can also be changed in System
   Settings.
6. If no signal arrives, verify that this is a local Codex task, hooks are
   enabled, and the Breather entries are trusted. If needed, test a new local
   task; do not close unrelated running projects. A new Breather process waits
   for a fresh signal even if Codex already trusted the hooks.

Breather does not remind after every response. A Stop signal is only a safe
moment to evaluate the research-based fatigue score, and cooldown rules prevent
duplicate reminders.

## Safe diagnostics

Use **Export diagnostics** and review the generated report before sharing it.
It should contain technical status and stable error codes, never prompts,
responses, transcripts, project paths, credentials, raw identifiers, provider
settings, or work history. If any private content appears, do not share it and
report that as a security issue.

For a normal bug, use the repository's bug-report form. Include:

- Breather version;
- macOS version family and Intel or Apple silicon;
- what you expected and what happened;
- safe steps to reproduce;
- the reviewed diagnostics report, if useful.

## Repair and removal

**Repair Codex setup** is idempotent: it restores Breather's own hooks while
preserving unrelated Codex hooks. It does not approve hook trust.

**Disconnect Codex** stops new Codex monitoring signals and leaves Breather's
history, local authentication file, and unrelated hooks intact. The choice
survives restart; use **Reconnect Codex** when you want the hooks installed
again. Removing the application from `/Applications` is a separate step. Use
**Delete local history** only when you also want the local activity record
removed.

If the app was removed before Disconnect, reinstall the same signed build and
use the in-app control before removing it again. The repository's legacy CLI
manages Claude, not Codex; do not run it for this setup. The package is not
published to npm, so ordinary users should not depend on `npx`. Avoid deleting
the whole Codex `hooks.json`, which may contain other tools' hooks. Existing
Claude integration files are deliberately left untouched by this build.

## Installation safety

Install only a DMG from the official Releases page. A public build should show
a valid Developer ID signature and Apple notarization. Do not use `xattr -cr`
or disable Gatekeeper to make an untrusted build run. Unsigned workflow
artifacts are for internal testing only.

Breather is a wellbeing reminder, not a medical device. It does not diagnose,
treat, or prevent a health condition. Seek qualified help for medical concerns.
