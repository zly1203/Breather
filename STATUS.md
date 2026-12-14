# Development status

- Snapshot: 2026-12-14
- Release state: 0.2.0 development candidate; public-release acceptance incomplete
- Declared package, Cargo, lockfile, and Tauri versions: 0.2.0

## Easy product review

Run `npm run preview`, then open `http://127.0.0.1:18743` on this Mac.
The review page serves the actual `ui/` files in a 320×420 frame with simulated
data and selectable states: first Start, monitoring with/without activity,
tired, Paused, setup error, and a pause-problem demonstration that opens the
actual failed-action result immediately. Buttons and the slider are interactive. Scenario
selection resets the example, so destructive controls affect only sample data.
No real monitoring, notifications, file export, autostart, or provider settings
are changed. Native integration still needs a separate acceptance run.

The visual identity is fixed: preserve the existing illustrations, palette,
typography, tone, and compact no-scroll layout. Changes may improve clarity,
accessibility, feedback, and interaction without redesigning the app. Preview
navigation and progress notes sit outside the app and are not shipping UI.

This preview is not a completed dual-tool or signed release. Completed and
remaining work is shown next to it and tracked below.

### Preview feedback follow-up

- Main and Help views now use one `Monitoring` label, whether Claude is between
  turns or answering. The slider reads `Remind me` / `Less often` / `More often`.
  It is quiet by default: `Updated` appears briefly only after an adjustment,
  and a rejected adjustment says `Previous level kept`. No permanent Saved label.
- A new paper-textured sage/cream plug illustration represents connection or
  local-storage issues. It shares the existing character slot and fade; the
  original cup/lamp/cat, scoring model, and reminder messages are unchanged.
- The preview's ambiguous "save failure" scenario is now a pause-problem demo.
  It starts with the result: paused now; keep Breather open because quitting
  and reopening may turn monitoring back on. This warning is shown only after
  a failed Pause observed by the UI, not inferred from unrelated history issues.
  It survives Help navigation and clears on persistence recovery or Resume.
- Node suite rerun: 155 passed, including status/illustration, temporary-feedback
  timing, and pause-warning recovery regressions.
  No native reinstall or backend changes in this follow-up.
- Browser checked at 320×420: unified running label, matched attention artwork,
  repair returning to Paused, and the complete failed-pause Help message.
- Artwork and exact built-in generation prompts: [asset record](tools/preview/attention-artwork.md).

## Product history and current direction

- April: first macOS menubar implementation, three characters, local Claude
  activity, research-inspired reminders, and public-facing documentation.
- August: global multi-project accounting, explicit Start, compact no-scroll
  UI, and preservation of the original scoring constants and message pools.
- Before the pause: durable controls, private diagnostics, authenticated local
  events, defensive persistence, and release automation were added in the
  working tree. They were not a verified signed public release.
- December restart: checked current primary sources, fixed notification
  cancellation and small UX issues, and revalidated the local build. The user
  confirmed using both Claude Code and Codex. The next product milestone is
  bounded local dual-tool support, not a broad platform rewrite.

Keep: a gentle companion, local privacy, one person/one timeline, the existing
research-inspired five-dimension model and reminder text, a 320×420 no-scroll
window, and direct Start/Pause controls. The model estimates tool-use rhythm;
it does not measure human attention or diagnose fatigue. See [CONTEXT.md](CONTEXT.md)
for the dated competitive and evidence review.

## Implemented in this checkpoint

- Explicit first-use Start gate with setup status and safe retry.
- Durable Start/Pause/Resume preferences; paused monitoring stays paused after
  restart and immediately settles any active turn.
- Exactly one UserPromptSubmit and one Stop Hook, hot-loaded by running
  Claude Code sessions.
- Privacy-minimized local payloads with no prompt, reply, project path, or
  transcript content.
- One global active-time timeline across multiple Claude windows and projects.
- Submit-only interaction and density accounting, with idempotent lifecycle
  events and atomic reminder claims. Automatic Submit events in newer providers
  are a known measurement limitation, not verified human-only interactions.
- Five-minute restorative breaks and thirty-minute history boundaries.
- Versioned, forward-safe, atomic local state persistence and conservative
  configuration migration.
- A 320×420 no-scroll UI with visible monitoring state, live sensitivity
  feedback, failure rollback, and accessible Start controls.
- A Help panel for launch-at-login, notification testing, safe Claude repair
  and persistent disconnect, separate history deletion, and privacy-previewed
  local diagnostics export.
- Installation-specific, short-lived HMAC authentication on every local Hook
  request; the secret remains in a private local file and never enters the
  HTTP request, diagnostics, or UI output. Timestamp and nonce checks reject
  stale or replayed requests.
- Pull-request CI for formatting, strict lint, Rust and Node tests, syntax,
  package policy, dependency review, advisories, and version consistency.
- A manual-only universal macOS candidate workflow with an explicit Apple
  credential gate, signature/notarization validation, SHA-256 checksum, and
  build-provenance attestation. It cannot publish a release.
- Privacy, support, security, changelog, and human release/rollback guidance.
- Pause/Disconnect invalidate unsubmitted reminder and summary workers, even
  across rapid Resume or failed persistence. Successful history deletion also
  cancels old tickets. OS notifications already submitted are not retracted.
- Clear Monitoring/Paused labels and quiet adjustment feedback, explicit session-statistic scope,
  last-good-value refresh with stale-response rejection, a larger Help target,
  and wrapping support messages.
- Node 24 CI and Node 22+ developer CLI requirement, replacing EOL Node 18/20
  support declarations.

## Verification on 2026-12-14

- Rust tests: 172 passed, including queued-notification invalidation and
  Pause/Resume generation boundaries.
- Node tests: 155 passed after the preview feedback follow-up, including real
  asynchronous UI-state behavior and error-illustration recovery.
- Clippy (all targets/features, warnings denied), formatting, syntax, repository
  policy, and diff checks: passed.
- npm dependency audit: 0 known vulnerabilities reported by the registry.
- Apple-silicon Tauri debug build: passed (`--no-bundle`). No app was installed,
  no Claude settings were changed, and no release was published in this restart.
- Browser rendering at 320×420: Monitoring state, Paused/Resume state, Help controls,
  and the multiline failed-pause message were visibly checked with simulated
  data. This does not replace native macOS notification or accessibility QA.
- The local default SDK selected a newer SDK unsupported by the installed
  linker. Checks/build succeeded with the already-installed compatible SDK:
  `SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.5.sdk`.
- Local Node tests ran on the existing Node 20.19.4 installation. The updated
  Node 24 CI and Rust advisory job still need a fresh hosted run.

## Close-out sequence and acceptance criteria

1. **Current implementation checkpoint:** the December fixes and checks above
   are complete. Preserve this checkpoint; do not confuse an earlier
   installed app or old test count with this snapshot.
2. **Codex-first local compatibility:** next implementation milestone. Do not
   launch Claude, change its live settings, or require it for testing. Preserve
   its existing compatibility code; mixed-provider live acceptance is deferred.
   - One shared fatigue engine, with small provider-specific lifecycle adapters
     and provider-namespaced anonymous IDs. No transcript parsing.
   - Codex uses `turn_id`; Claude uses `prompt_id`. Codex connection must
     distinguish configuration, required Hook trust, and observed events.
   - Failure/interruption closes a matched turn without creating a reminder.
     Register only events supported by the installed provider version.
   - Check current automatic-submit behavior, long background tasks, sleep/wake,
     and user absence. Do not advertise human-only counts or precise attention
     time without reliable signals. Keep this gap explicit instead of silently
     discarding the research model.
   - Cloud-orchestrated Codex, remote-only Claude, other editors, accounts,
     telemetry, billing, and a generalized adapter framework are deferred.
   - Pass a real submit/complete/cancel cycle in each supported local tool and
     mixed parallel sessions; paused or untrusted integrations must not claim
     active collection. Current code still supports Claude Submit/Stop only.
3. **Signed beta and release:** run hosted checks, finish the release gates
   below, then test with 5–10 people for 3–5 working days. Ask whether setup
   worked, reminders were well timed, and they want to keep it running. Collect
   voluntary feedback and explicitly shared diagnostics; do not add accounts
   or remote analytics just to run the beta. Publish only after blockers close.

The next coding task is step 2. Do not add unrelated features before this loop
is working and testable. Completing step 1 alone is not public-release readiness.

## Not released yet

- The public baseline was verified on GitHub: [v0.1.0](https://github.com/zly1203/Breather/releases/tag/v0.1.0),
  published April 21, 2026, with `Breather_0.1.0_universal.dmg`. No 0.2.0 release
  or new installable bundle has been published. A source checkpoint or pull
  request is not an app update and does not replace an installed copy.
- Obtain and configure the Developer ID Application identity and notarization
  credentials; no secret belongs in this repository.
- Confirm the long-term production bundle identifier before the first signed
  0.2.x release. The current identifier remains `com.breather.dev`.
- Choose the public publisher/maintainer name and replace the Cargo author
  placeholder (`you`) before signing the first public candidate.
- Enable and test GitHub private vulnerability reporting before linking users
  to the security-advisory form.
- Confirm that the PolyForm Noncommercial license matches the intended beta
  audience, especially if professional/workplace developers are invited.
- Produce and verify a signed, notarized, stapled universal candidate on clean
  Intel and Apple silicon Macs.
- Complete every human gate in RELEASE.md, including upgrade, failure,
  privacy, concurrency, soak, support, and rollback checks.
- Run a small private beta before publishing release notes and artifacts.
- Remove the unreleased notice after the new release is available.
