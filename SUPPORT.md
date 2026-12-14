# Breather support

## Supported systems

The 0.2.x line targets:

- Intel Macs on macOS 10.15 Catalina or later;
- Apple silicon Macs on macOS 11 Big Sur or later;
- currently supported Claude Code releases that provide UserPromptSubmit and
  Stop hooks.

The release candidate is built as one universal macOS application. Other
operating systems and other AI coding tools are not supported yet.

The December development snapshot has not passed a fresh signed universal
build or mixed-tool acceptance. Local Codex is the next planned integration;
it is not recorded by the current app. Newer Claude automatic turns can affect
interaction counts, and a failed or interrupted turn may remain active until
the 30-minute safety cap. Treat displayed time as estimated tool activity.

## Before reporting a problem

1. Open Breather from the menu bar and check its monitoring status.
2. Confirm that you clicked **Start monitoring** at least once and that
   monitoring is not paused.
3. Check the Claude connection, last-signal, and history rows under **Help**.
4. Use **Repair Claude setup** if the Hook is missing or unhealthy.
5. Use **Send test notification** if activity is recorded but reminders never
   appear. macOS notification permission can also be changed in System
   Settings.
6. If a running Claude session still does not send signals a few seconds after
   repair, restart only that Claude session. Other projects can keep running.

Breather does not remind after every response. A Stop signal is only a safe
moment to evaluate the research-based fatigue score, and cooldown rules prevent
duplicate reminders.

## Safe diagnostics

Use **Export diagnostics** and review the generated report before sharing it.
It should contain technical status and stable error codes, never prompts,
responses, transcripts, project paths, credentials, raw identifiers, Claude
settings, or work history. If any private content appears, do not share it and
report that as a security issue.

For a normal bug, use the repository's bug-report form. Include:

- Breather version;
- macOS version family and Intel or Apple silicon;
- what you expected and what happened;
- safe steps to reproduce;
- the reviewed diagnostics report, if useful.

## Repair and removal

**Repair Claude setup** is idempotent: it restores Breather's own hooks while
preserving unrelated Claude hooks.

**Disconnect Claude** stops new monitoring signals and leaves Breather's
history, local authentication file, and unrelated hooks intact. The choice
survives restart; use **Reconnect Claude** when you want the hooks installed
again. Removing the application from `/Applications` is a separate step. Use
**Delete local history** only when you also want the local activity record
removed.

If the app was removed before Disconnect, reinstall the same signed build and
use the in-app control before removing it again. Developers running this
repository can use its local CLI `status` and `uninstall` commands. The package
is not published to npm, so ordinary users should not depend on `npx`. Avoid
deleting the whole `~/.claude/settings.json` file because it may contain other
tools' settings.

## Installation safety

Install only a DMG from the official Releases page. A public build should show
a valid Developer ID signature and Apple notarization. Do not use `xattr -cr`
or disable Gatekeeper to make an untrusted build run. Unsigned workflow
artifacts are for internal testing only.

Breather is a wellbeing reminder, not a medical device. It does not diagnose,
treat, or prevent a health condition. Seek qualified help for medical concerns.
