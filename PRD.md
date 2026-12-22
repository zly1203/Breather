# Breather: Product Requirements Document

> A quiet reminder that you're still human.

## 1. The problem

### What's happening

AI-assisted coding is becoming the default way to build software.
Whether the tool is Claude Code, Cursor, Copilot, or Windsurf,
the interaction cadence is high, and the natural breaks that used
to punctuate programming (compile waits, reading docs, typing code
by hand) are largely gone.

Developers are starting to notice a new sensation. It isn't the
familiar "stuck on a problem" friction. It's an "I can't stop"
emptiness. You look up and hours have passed.

### Supporting data

| Source | Finding |
|---|---|
| BCG 2026 (n=1488) | 14% of AI users in a US-worker survey reported "AI brain fry"; not a measurement of Breather's efficacy. |
| K. Anders Ericsson | Even world-class experts cap high-effort cognitive work at 3 to 5 hours per day. |
| METR 2025 / 2026 | The early-2025 study found slower completion in its specific sample. The 2026 follow-up warns that current estimates are unreliable. |
| Ultradian-rhythm hypothesis | Inspired the 90-minute curve; not a universal calibrated work limit. |

See [the current evidence review](CONTEXT.md#december-2026-reassessment) for
sources, changes in the competitive landscape, and measurement limitations.

### Why existing tools fall short

General-purpose reminders, AI-aware alternatives, and Claude's own wellbeing
controls now exist. Breather must earn continued use through sensible timing,
clear controls, and a warm, compact interface without reading conversations.
These are product hypotheses; competitor absence is no longer the rationale.

---

## 2. Design philosophy

### Cognitive-science foundation

Related research on sustained effort, reinforcement, and stopping points
informs the design. The five-dimension score is a reminder heuristic, not a
validated measurement of brain fatigue. Its original constants and message
pools remain intact while real-world usefulness is evaluated. The historical
reasoning and its limitations are in [CONTEXT.md](CONTEXT.md).

### What Breather is

**Breather wants to be the friend who taps your shoulder when
you're deep in the work.**

Core principles:

- **Gentle.** A reminder is an invitation, not an order. Ignore it
  any time.
- **Warm.** Every message should feel like a friend's concern, not
  a system warning.
- **Unintrusive.** Show up at the right moment, say it once, don't
  nag.
- **Respectful.** The user is an adult. We offer awareness, not
  decisions.
- **Attuned.** Remind based on actual patterns, not a mechanical
  countdown.

### Visual language

- Three illustrated characters (a tea cup, a desk lamp, a sleepy
  cat) as state indicators. Organic, hand-drawn feel.
- Breathing UI: Outfit typeface, frosted-glass surfaces, generous
  `rgba()` transparency, a soft green-leaning palette.
- No emoji, no pure black, no oversaturated color.
- No fixed-width timers or countdown digits.

---

## 3. Audience

Developers using AI coding tools in their daily work, regardless of
tool or experience level. If you've ever finished a long AI-coding
session feeling that specific kind of hollow tiredness, Breather
is for you.

---

## 4. Product definition

### One-line positioning

> **Breather: a gentle companion that restores the stop signals
> AI removed.**

### Form factor

**macOS menubar app** (Tauri), listening to AI coding activity via
local Codex hooks. The legacy Claude adapter remains in source, inactive in
the current Codex-first desktop build.

- A small menubar icon; click to open the status window.
- No Dock icon. Stays out of the way.
- Launch-at-login is available as an explicit choice in Help.
- Codex is the current implementation priority; cloud orchestration and live
  mixed-provider acceptance are excluded from this milestone.

### Architecture

```
Local Codex (Submit / Stop / Interrupt / SessionEnd hooks)
    │  codex.sh → authenticated loopback HTTP POST
    ▼
Breather menubar app (Tauri, localhost:17422)
    ├── Rust backend
    │   ├── HTTP server (Axum): receives hook events
    │   ├── State manager: session + history in ~/.breather/state.json
    │   ├── Fatigue engine: 5-dimension score, threshold from slider
    │   ├── Notifications: native macOS via mac-notification-sys
    │   └── Background timer: detects session timeout, sends summary
    └── Web frontend (HTML / CSS / JS in WebView)
        ├── Character illustrations (idle / fresh / tired) and attention status
        ├── Session stats (Today, Now, Interactions)
        └── Intensity slider (1 to 100, continuous)
```

### Core features

#### F0. Explicit activation and recovery

Hook setup runs automatically, but lifecycle events are acknowledged
without being recorded until the user explicitly clicks **Start monitoring**.
Setup remains pending until Codex hooks have been reviewed by the user and a
verified local submission and matching Stop are observed. An interrupted
turn, an isolated event or another task's reply cannot complete setup.
Breather never grants hook trust itself. Unreadable settings must not
silently re-enable a previously disconnected integration.
The UI exposes checking, ready, Monitoring, Paused, not-found, and error states,
with a safe retry path. Working and between-turn states share the Monitoring
label; the illustrations and statistics communicate activity without a second
On/Active label. After the first Start, monitoring resumes automatically
on later launches unless the user explicitly paused or disconnected it. Pause
is an immediate activity boundary and survives restart. The sensitivity slider
remains available and applies changes to the current work period immediately.

#### F1. Smart session tracking

Not just a clock. Tracks:

- Active duration on one global timeline. Overlapping Codex
  sessions never multiply the clock.
- Interaction count (one accepted UserPromptSubmit = one interaction;
  Stop never increments it).
- Prompting density over a sliding window, based on submissions rather
  than clustered background completions.
- Values estimate observed tool activity, not verified human attention.
  Providers can emit automatic Submit events. Autonomous loops, work
  while away, and mixed-tool coverage require explicit compatibility testing;
  the current candidate must not promise human-only interaction counts.
- A five-minute all-idle gap resets continuous fatigue without splitting
  history. A 30-minute all-idle gap closes the work block and writes a
  summary.

#### F2. Context-aware reminders

Reminders are driven by a five-dimension fatigue score, not a fixed
Pomodoro timer. The dimensions are:

1. **Session duration**: exponential curve around the ~90-minute
   ultradian rhythm.
2. **Cumulative daily work**: today's total minutes.
3. **Prompting density**: recent interaction rate vs. the
   preceding window (detects frustration loops).
4. **Break debt**: time since the last real break, factoring in
   break quality.
5. **Time of day**: multiplier that makes late-night work feel
   fatigued sooner.

When the combined score crosses the user's threshold, Breather uses
an accepted Stop event as the natural delivery boundary and then picks
a message. The score check and cooldown reservation are atomic, so
several Codex tasks finishing together can produce at most one
reminder. Reminders have a jittered cooldown to avoid habituation.

#### F3. Continuous intensity control

A single slider (1 to 100) controls sensitivity:

- **Less often (1)**: threshold ~80, first check-in target 60 minutes.
- **Balanced (50)**: threshold ~58, first check-in target 45 minutes.
- **More often (100)**: threshold ~35, first check-in target 25 minutes.

If fatigue has not already triggered a reminder in this work block,
the first check-in waits for the next matched Stop at or after the target
in continuous active time. Overlapping projects share this boundary.
Changing the slider or taking a short break does not rearm a delivered
check-in. For continued work, a gentle follow-up targets the slider time
plus 10 minutes since the later of the last reminder and last real break.
It needs a new submission within the last 10 minutes. Fatigue can trigger
earlier. The cooldown varies around 30–45 minutes by intensity, with a
30-minute minimum within a block. A clear OS submission error releases
the reservation and defers evaluation for one minute; dismissal does not.

Intermediate values interpolate smoothly. The slider also governs
when the character changes to "tired." Adjustments save automatically with a
brief Updated confirmation; failures restore the last accepted level. Changing
the level while paused does not resume monitoring.

#### F4. Warm notification text

- Native macOS notifications, with Breather's own app icon.
- Each reason / severity combination has a pool of handwritten
  messages. The tone stays friend-like at every severity.
- Silent by default (no sound) so reminders don't interrupt flow.

#### F5. Session summary

- When a session goes stale (30 minutes of inactivity), the
  background timer closes it and optionally sends a summary
  notification for sessions of meaningful length.
- History is kept in state.json (last 50 sessions).

#### F6. Safety net

- Codex hook delivery failures fail open and stay silent for every event;
  they never inject context, block a task, or start model work.
- Interrupt and SessionEnd settle only matched activity and never remind.
  Missing ending events are bounded by the existing 30-minute safety cap.
  For the final capped turn, an exact Stop before five idle minutes can
  still prompt a check without crediting extra time. New work, Pause,
  disconnect or cancellation invalidates that opportunity.
- The app installs only Codex hooks (idempotent; preserves unrelated hooks).
  Connection and persistence issues are explained in Breather's Help panel.

#### F7. The three characters

| State | Character | When it shows |
|---|---|---|
| Idle | 🍵 Tea cup | No active session |
| Fresh | 💡 Desk lamp | Session active, fatigue below threshold |
| Tired | 🐱 Sleepy cat | Session active, fatigue at or above threshold |

Fade transitions between states. No countdown clock, no numeric
progress bar.

A matching paper-textured plug illustration temporarily replaces the character
when setup or local storage needs attention. It shares the same illustration
slot, palette, and fade transition. It is not another fatigue level and is not
shown for ordinary Pause or intentional Disconnect.

---

## 5. Non-goals

- No gamification or achievement systems.
- No team features.
- No exercise coaching.
- No forced lockouts or blocking (ignore any reminder at will).
- No paid tier in the initial release; the source is open.

---

## 6. Tech stack

| Layer | Tool | Notes |
|---|---|---|
| Desktop framework | Tauri v2 | Rust backend + system WebView, ~10MB |
| Backend | Rust + Axum | HTTP server, state, fatigue engine |
| Frontend | HTML / CSS / JS | Outfit (bundled locally), frosted-glass UI |
| Hook | Bash + curl | Minimal local Submit + Stop lifecycle events |
| Notifications | mac-notification-sys | Native macOS, bound to app bundle ID |
| Persistence | JSON | `~/.breather/state.json`, atomic writes |
| Autostart | tauri-plugin-autostart | Optional toggle in Help |

### Install

Drop `Breather.app` into `/Applications`. On first launch the app:

1. Writes `~/.breather/codex.sh`.
2. Registers UserPromptSubmit, Stop, Interrupt, and SessionEnd in
   `$CODEX_HOME/hooks.json` (normally `~/.codex/hooks.json`), preserving other hooks.
3. Offers **Connect Codex** to show the review instructions. Only a verified
   submission and corresponding completed reply make setup ready. No pending
   Start is stored or queued.
4. Shows **Ready to start** and restores the dashboard with the current
   sensitivity. Only a separate click on **Start monitoring** starts recording.

Returning Codex users retain their Start/Pause choice, but a new Breather
process waits for a fresh complete turn to verify the connection. Switching from old Claude-only
history preserves statistics and requires a new explicit Start. No Claude
configuration is inspected or modified.

The legacy CLI (`bin/breather.js`) manages Claude only; it is not a fallback
for Codex setup. Codex trust review stays in Codex's own UI (or CLI `/hooks`).

### State

`~/.breather/state.json` is local-only and looks roughly like:

```json
{
  "schema_version": 2,
  "current_session": {
    "start_time": 1679234567890,
    "interaction_count": 42,
    "recent_interactions": [],
    "last_reminder_time": null,
    "active_ms": 5400000,
    "continuous_active_ms": 1800000,
    "in_flight": []
  },
  "today": {
    "date": "2026-04-20",
    "total_minutes": 180,
    "active_ms": 10800000,
    "sessions": 3
  },
  "last_session_summary": null,
  "history": [],
  "intensity": 50
}
```

---

## 7. Success signals

What "good" would look like if measured. These are aspirational
targets for a future evaluation, not current numbers.

- **Retention.** Installed users keep the app running past the
  first week.
- **Low-friction.** Reminders are not reported as intrusive in
  qualitative feedback.
- **Useful timing.** Users feel the reminders arrive at sensible
  moments most of the time.
- **Behavior change.** Average session length drops after
  installation.

---

## 8. Scope

### Current 0.2.0 development snapshot (unreleased)

- Tauri macOS menubar app with a manual universal Intel + Apple silicon
  candidate workflow. Public distribution remains gated on Developer ID
  signing, notarization, clean-device verification, and private beta sign-off.
- Explicit first-use Start, visible operational status, and setup retry.
- Local Codex Submit/Stop/Interrupt/SessionEnd → authenticated HTTP → app.
- Session tracking (duration, interaction count, density).
- Five-dimension fatigue score + intensity-driven threshold.
- Continuous intensity slider (1 to 100, linear interpolation).
- Warm notifications with randomized message pools.
- Three-character state indicator with cross-fade transitions.
- Automatic session close and optional summary notification.
- Rolling history (last 50 sessions).
- Non-blocking, silent hook transport; setup and save feedback stays in the app.
- Breathing-room UI (Outfit font bundled locally, frosted glass).
- Local-only diagnostics with allowlisted technical fields and explicit export;
  no automatic upload, remote analytics, session replay, or user account.
- A compact Help panel with durable Pause/Resume, launch-at-login,
  notification testing, idempotent Codex repair, persistent disconnect,
  privacy-previewed diagnostics export, and separate local-history deletion.
- Maintainer CI, dependency/advisory checks, release checklist, checksums,
  provenance attestation, and rollback guidance.

### Next bounded milestone

Finish real Codex acceptance: trusted hooks, explicit Start, multiple local
tasks, completion/cancel, Pause/Resume and no Claude side effects. Preserve the
research model and original reminder copy. No mixed-provider coverage is
claimed until separately implemented and accepted. See [STATUS.md](STATUS.md).

### Deferred directions

- More refined pattern detection (e.g., explicit frustration-loop
  heuristics, repeated near-identical prompts).
- Expansion to other AI coding tools (Cursor, VS Code extensions).
- Optional, off-by-default aggregate usage statistics only if a future product
  decision genuinely needs them and the privacy notice is updated first.
- User-editable reminder text.
- Signed automatic updates after the manual release path is proven reliable.

---

## 9. Open questions

1. **Reminder frequency balance.** Needs real-user feedback.
2. **Cross-platform.** What's the cleanest expansion path to
   Cursor and VS Code? The hook mechanism is different.
3. **Privacy vs. insight.** All data is local. Is there ever a
   case for optional anonymous aggregation?

---

## Appendix: core references

- Lembke, A. (2021). *Dopamine Nation*. Dutton.
- Wiehler, A. et al. (2022). *Current Biology*, 32(16), 3564-3575.
- Dietrich, A. (2003). *Consciousness and Cognition*, 12(2), 231-256.
- Ericsson, A. and Pool, R. (2016). *Peak*. Houghton Mifflin.
- Alter, A. (2017). *Irresistible*. Penguin.
- Bedard, J. et al. (2026). When Using AI Leads to "Brain Fry." *HBR*.
- Csikszentmihalyi, M. (1990). *Flow*. Harper and Row.
- Schultz, W. (2016). *Dialogues in Clinical Neuroscience*, 18(1), 23-32.
