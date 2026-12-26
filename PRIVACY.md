# Breather privacy notice

Effective for the 0.2.0 development candidate. Last updated: 2026-12-24.

Breather is designed to work locally on your Mac. It does not require an
account and the application does not include remote analytics, advertising,
crash reporting, or session replay.

## What Breather processes

Codex supplies JSON context to a short-lived local hook process; that
provider-supplied context can include content. Breather's hook extracts only
lifecycle metadata and discards the rest without inspecting prompt/response
text or writing it to disk. The payload forwarded to the app is limited to:

- the provider name and lifecycle event type;
- a short, installation-scoped one-way session identifier;
- a short, installation-scoped one-way turn identifier for turn events.

Breather uses these signals to calculate active time, interaction counts,
breaks, and reminder eligibility. The hook does not send the app prompt text,
model responses, transcripts, project names, project paths, source code,
clipboard contents, or keystrokes.

If you choose a folder in **Open Codex project**, Breather passes that path
to the installed Codex app to open it. Breather does not save the path in
activity history or diagnostics.

## Where data lives

Settings, current activity, up to 50 completed work blocks, a private local
request-signing secret, and bounded technical diagnostics are stored under
`~/.breather` on your Mac. Codex hook registration is stored in
`$CODEX_HOME/hooks.json` (normally `~/.codex/hooks.json`). The desktop build
does not access Claude settings; legacy Claude adapter code remains in the
repository. Communication between the hook and app is limited
to the loopback interface on the same Mac. Each request carries a short-lived
HMAC proof with a timestamp and one-time nonce; the long-lived secret stays in
its private file and is never sent to the local HTTP service.

When an existing hooks file changes, a recovery copy such as
`hooks.json.bak.*` can remain beside it. This is a copy of the **whole**
previous hooks configuration, including any unrelated entries. Keep it
private. Recovery copies of replaced scripts or damaged Breather state
may remain under `~/.breather`. Neither disconnecting nor deleting the
active history removes these backups or a report you previously exported.

Breather makes no remote telemetry requests. Only when you choose **Check
for Updates…** does the app request public release metadata from GitHub.
GitHub receives ordinary connection information including your IP address and
a fixed Breather user agent, not your installed version, activity or diagnostics.
Version comparison is local. There are no background checks or automatic installs.
Opening a release or feedback page in your browser is a separate choice;
the destination receives the information browsers normally send to websites.

## Diagnostics and support

Diagnostic export is user-initiated. The report is rebuilt from an allowlist of
technical fields: Breather version, build number and channel, operating-system family,
CPU architecture, minute-level timestamps, typed component/outcome events, and
stable error codes. Examples are a verified connection and a failed attempt
to submit a notification. A build number identifies a build, not a person.
Local diagnostics are retained for at most seven days and
bounded to 5 MiB.

The export excludes prompts, responses, transcripts, project paths, raw
session identifiers, credentials, provider settings, and work-history contents.
Breather shows a privacy summary before export. You can inspect the saved
report before choosing whether to share it. It is never uploaded automatically.

**Help → Feedback** previews a shorter, optional summary: build, CPU
architecture, an abnormal-exit flag if present, and distinct allowlisted
error codes for that build. It excludes activity and event timestamps.
Local build numbers can contain the time the app was built. **Copy summary** puts
it on your system clipboard. **Open GitHub** opens a fixed public issue
page without filling in or submitting any data. If you paste a summary into
a public issue and submit, others can read it.

If you attach a report or description to GitHub, that information is processed
under GitHub's privacy terms and the visibility of the place where you post it.
Review attachments before sharing them.

## Your controls

On first use, a matching submission and completion confirm the connection.
Pending setup identifiers and last signal time are held in memory. A
successful connection may be logged locally without those identifiers.
Breather waits for you to click **Start monitoring**
before recording activity. Later launches retain your monitoring preference.

You can pause monitoring without removing the app. Removing Breather's hooks
stops new Codex lifecycle signals while leaving history intact. Deleting local
history is a separate action so it cannot happen accidentally. See
[SUPPORT.md](SUPPORT.md) for safe removal instructions.

## Future telemetry

Remote diagnostics or product analytics will not be silently added. If a
future version offers them, they must be optional, off by default, documented
here, limited to allowlisted aggregate fields, and separable from Breather's
core operation.

## Contact

For a privacy question, open a GitHub issue without including private work
content. For a possible security vulnerability, use the private reporting path
in [SECURITY.md](SECURITY.md).

Breather is a wellbeing reminder, not a medical device or medical advice.
