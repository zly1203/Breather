# Development status

- Snapshot: 2026-12-24
- Release state: 0.2.0 development candidate; public-release acceptance incomplete
- Declared package, Cargo, lockfile, and Tauri versions: 0.2.0

## Local release preparation

- A manual check distinguishes a same-version public build from a local
  candidate. Build IDs are not used to decide which version is newer.
- Added [private beta instructions and FAQ](docs/beta-guide.md) and
  [draft release copy](docs/release-notes-0.2.0.md). No public installer
  or external invite is issued by these changes.
- Local checks: 190 Rust library tests excluding the legacy hook installer,
  5 JSON regressions and 95 Codex/UI/dashboard Node tests passed. Formatting
  and strict Clippy passed. The 0.2.0 signed distribution and human gates
  in RELEASE.md are still pending.

## Maintainer tools · 2026-12-24

- Local, pre-release changes: [Pulse](tools/pulse/README.md) reads public GitHub
  installer counts, open issues and latest CI on demand; 0.1 is separate.
  It is not a hosted service, an alert subscription or a measure of users.
- Help → Feedback previews a copyable summary; users choose whether to
  submit on GitHub. No remote error service. Right-click → Check for Updates
  contacts GitHub only when requested. No automatic installation.
- Website analytics is disabled pending a public hostname and Cloudflare
  Web Analytics configuration. Developer enrollment, release signing, native
  acceptance, beta and release remain separate gates. See RELEASE.md.
- Local verification: 189 Rust library tests (legacy hook installer filtered),
  95 Node tests (UI, Codex hook fixture and dashboard), rustfmt, strict Clippy
  and repository policy passed. No live provider session, installation, hosted
  CI for these edits or signed-package test is implied by these results.
  Public data showed 0.1 only at this check; recheck it before publishing.

## Prior checkpoint · 2026-12-22

- Onboarding verifies a matching local submission and completed reply.
  Interrupted, isolated or mismatched signals are insufficient. A fresh
  installation waits for **Start monitoring**; prior Start/Pause is retained.
  Unknown or damaged connection preferences block silent hook changes.
- First check-in targets 60/45/25 active minutes from less to more often,
  with follow-up targets of 70/55/35 more minutes and safeguards for overlapping
  tasks, inactivity, delayed completions and duplicate reminders. See [PRD](PRD.md).
- Help includes a build ID, a copyable public feedback link and clearer
  troubleshooting. Private diagnostic export remains opt-in and local.
- Verified locally: 235 Rust tests and 91 targeted Node tests (UI, Codex hook
  and package); rustfmt, strict Clippy and optimized Apple silicon app build.
  Verified all three license resources against source. This is not a signed
  release or a clean-machine acceptance run. Older counts below are historical.
- The maintainer is zly1203. Personal use at work is covered by the
  [individual permission](INDIVIDUAL-USE.md). GitHub Issues and private
  vulnerability reporting were confirmed enabled. Verify the public templates
  after merge. [Sprout artwork](docs/sprout-artwork.md) now supplies the
  website, desktop icon and monochrome menu bar silhouette. Rebuild these
  desktop resources with `tools/build-icons.sh` using librsvg and Tauri.
- GitHub configuration verified: main requires the three CI checks with
  strict updates, including for admins. The macos-release environment allows
  only main, requires approval by zly1203 and disallows administrator bypass.
  These settings do not provide Apple credentials or publish a release.

## Easy product review

Current source: **Codex-first**, not a released app. The desktop entrypoints
do not launch Claude, inspect its settings, or install its hooks. The previous
Claude compatibility code is retained for later work. Real integration and
native notification acceptance are still pending.

Run `npm run preview`, then open `http://127.0.0.1:18743` on this Mac.
The review page serves the actual `ui/` files in a 320×420 frame with simulated
data and selectable states: first connection, ready to start, monitoring with/without activity,
tired, Paused, setup error, and a pause-problem demonstration that opens the
actual failed-action result immediately. Buttons and the slider are interactive. Scenario
selection resets the example, so destructive controls affect only sample data.
No real monitoring, notifications, file export, autostart, or provider settings
are changed. Native integration still needs a separate acceptance run.

The visual identity is fixed: preserve the existing illustrations, palette,
typography, tone, and compact no-scroll layout. Changes may improve clarity,
accessibility, feedback, and interaction without redesigning the app. Preview
navigation and progress notes sit outside the app and are not shipping UI.

This preview is not proof of live integration or a signed release. Completed and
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
  confirmed using both Claude Code and Codex, then prioritized Codex-only work.
  Live Claude and mixed-provider testing are deferred, not prerequisites for
  this milestone.

Keep: a gentle companion, local privacy, one person/one timeline, the existing
research-inspired five-dimension model and reminder text, a 320×420 no-scroll
window, and direct Start/Pause controls. The model estimates tool-use rhythm;
it does not measure human attention or diagnose fatigue. See [CONTEXT.md](CONTEXT.md)
for the dated competitive and evidence review.

## Foundation checkpoint (before Codex-first integration)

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

## Foundation verification on 2026-12-14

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
  Node 24 CI and Rust advisory checks had not yet run at this checkpoint.

## Codex-first implementation on 2026-12-14

- A dedicated Codex adapter handles Submit, Stop, Interrupt, and SessionEnd.
  It sends only authenticated anonymous metadata to loopback, never model
  requests, conversation context, or transcripts. Stop returns neutral JSON;
  the other events produce no output. Failures do not block the coding task.
- Setup writes only Codex's own user hooks file, preserves unrelated entries,
  supports custom `CODEX_HOME`, and never grants hook trust. The app distinguishes
  installed configuration from a fresh authenticated signal. First collection
  still requires Start; an old Claude Start is not inherited.
- State schema 3 preserves v2 totals, namespaces Codex IDs, matches exact
  session/turn pairs, and keeps a bounded set of terminal receipts to avoid
  reopening finished turns. Interrupt/SessionEnd never trigger reminders.
- The old research thresholds, scoring weights, reminder message pools,
  illustrations, font, palette, and 320×420 layout are unchanged. Help and
  setup wording now refer to Codex; no extra provider-selection UI was added.
- Independent source review found a Stop output-contract mismatch; the adapter
  was corrected to return `{}` rather than injecting a message or decision.
- UI verification: the review → observed signal → Ready → explicit Start
  journey passed in the isolated preview. Main and Help both measured exactly
  320×420 without scrolling or overflow. A subsequent copy-only refinement
  distinguishes returning users (Waiting for Codex) from first-use setup;
  UI tests passed, but the browser was unavailable for a second visual check.
- Final local checks: 197 Rust tests and 195 Node tests passed; the latter ran
  on bundled Node 24.22.3. Strict all-target/all-feature Clippy, formatting,
  repository policy, and whitespace checks passed. The Apple-silicon debug
  build passed with `--no-bundle`; no installable bundle was produced.
- Test discovery is now restricted to `tests/*.test.js`. A default recursive
  Node scan raced with transient Cargo build files; the explicit test scope
  prevents that build-artifact discovery failure.
- No native app launch, provider configuration installation, or model test
  conversation was performed. Local Codex CLI/app versions were read only.
- GitHub work is in [draft PR #1](https://github.com/zly1203/Breather/pull/1),
  on `codex/0.2.0-checkpoint`; `main` and public v0.1.0 are not changed.
- Hosted preflight exposed a retired macOS 14 runner and an outdated advisory
  parser. These are updated to macOS 15 and cargo-audit 0.22.2. Dependency review
  remains blocked until the repository's Dependency graph is enabled; checks
  are not being disabled or reported as passing.
- The working advisory checker now reports **10 vulnerability matches and 22
  allowed warnings** in the unchanged Rust dependency lockfile. This is a
  scanner result, not a conclusion that all affect macOS runtime. Triage and
  necessary upgrades are a release blocker; do not publish or install this as
  a finished build. Evidence: [hosted advisory job](https://github.com/zly1203/Breather/actions/runs/49294184332/job/151669103079).
  The hosted macOS test job was still queued when this checkpoint was recorded.

## CI repair on 2026-12-16

- The December 14 hosted test never started: GitHub could not allocate an
  arm64 Mac. CI and the manual universal candidate workflow now select the
  supported `macos-15-intel` pool. No test, audit, or release gate was removed.
- Enabled repository dependency alerts and Dependency graph through GitHub's
  documented API; the dependency comparison endpoint now responds successfully.
  Automatic dependency-update PRs were not enabled.
- The first repaired hosted run passed both dependency checks and obtained a
  Mac, then exposed 15 older Clippy string-formatting findings. Formatting-only
  fixes preserve rendered text. Local development and both workflows now share
  `rust-toolchain.toml` (Rust 1.88.0), preventing the previous 1.94/1.88 mismatch.
  All 397 tests, strict Clippy, formatting, and debug compilation were rerun
  successfully with the pinned toolchain before the follow-up push.
- Updated the affected locked dependencies: cookie 0.18.4, plist 1.10.0 /
  quick-xml 0.41.0, rust_decimal 1.43.0 (removes the old rkyv dependency),
  tauri-winrt-notification 0.7.3 (removes its old XML parser), serde_json 1.0.157,
  and url 2.5.9. Required supporting updates are rand 0.8.8 and form_urlencoded
  1.2.3. The direct JSON dependency now requires the fixed minimum version.
- cargo-audit 0.22.2 with the December 15 RustSec database reports **0 blocking
  vulnerabilities**, down from 10 matches. It still reports 19 informational
  warnings (unmaintained/unsound); these are not suppressed, resolved, or a
  blanket acceptance of risk. They remain a maintenance/release review item.
- Local verification: 197 existing Rust tests, 5 new bounded JSON security
  regressions, and 195 Node tests passed (397 total). npm audit reports zero
  vulnerabilities. The new tests cover nested private-token inputs, escaped
  aliases, depth limits, UTF-8 errors, and legitimate JSON controls.
  Strict all-target/all-feature Clippy, formatting, repository policy, and
  Apple-silicon debug compilation passed with the compatible local SDK.
- Review found no actionable defect in the scoped dependency/runner patch.
  No UI, fatigue rules, reminder text, provider settings, or installed app was
  changed. No Claude invocation, live hook test, merge, or release was performed.
- The follow-up hosted run passed both dependency gates and all Rust checks,
  then exposed a macOS-dependent NUL-character hook test. The adapter now parses
  and validates bounded raw JSON bytes before Bash substitution, so malformed
  IDs cannot silently become another valid ID. It uses core JSON::PP with
  explicit scalar-encoding support for older system Perl versions; private
  content is still discarded and known Stop failures still return neutral JSON.
- Added four hook regressions and two isolated migration tests. Exact prior
  Breather scripts upgrade with a backup; customized scripts are not overwritten,
  and user configuration, registration, and credentials remain unchanged.
  Final local tests: 199 Rust unit tests, 5 JSON security regressions, and
  199 Node tests passed (403 total), with strict Clippy, formatting, and
  repository policy checks passing. The final Apple-silicon Tauri debug build
  passed with `--no-bundle`. Independent review found no remaining
  actionable issue in the parser and migration changes.
- Hosted verification must be green on the current head of
  [draft PR #1](https://github.com/zly1203/Breather/pull/1/checks) before merge;
  local results alone do not establish hosted success or release readiness.

## Local test install and first-start UX on 2026-12-18

- The hosted checks on committed head `226dc1d` passed. This result does not
  cover the newer, local-only UI changes described below.
- Moved the old installed 0.1.0 app and generated build cache/bundles to Trash
  for recovery. Preserved source, artwork, preferences, activity history, and
  existing provider files. A private state backup was made before migration.
- Built and installed an Apple-silicon 0.2.0 local test app from `226dc1d`.
  Ad-hoc local signature and DMG integrity verification passed. The app launched
  successfully and registered the Codex-only connection, but monitoring was
  still off awaiting user approval and explicit Start. This is not a Developer
  ID-signed, notarized, universal, or publicly published release.
- User feedback: the bottom action was cramped and the disabled hook-review
  button was unclear. The local UI now uses a fixed-height layout with stable
  line boxes and a 28px bottom inset, preserving existing artwork, fonts, and
  palette. No scrolling or smaller text was introduced.
- First Start needs no slider adjustment. While waiting for Codex approval,
  a short guide replaces the statistics and slider. That explicit Start may
  complete once the backend observes a real signal. Not now, Escape, Help,
  setup/storage trouble, or a new window runtime cancels the pending request.
  Nothing grants hook trust, simulates real events, or resumes a paused user.
- Verification of this UI follow-up: 206 Node tests, repository policy/syntax,
  whitespace checks, optimized Apple-silicon bundle build, and local signature
  verification passed. Independent review found no blocking activation issue.
  Rust/runtime logic and dependencies are unchanged; Rust tests were not rerun
  for this UI-only update. The local simulated preview serves the new files.
- On December 19, after the user explicitly quit the app, installed this UI
  update from the verified read-only DMG and opened it successfully. The old
  app was moved to Trash for recovery; activity and preferences were preserved.
  Installed binary SHA-256: `23895f2a9dbf1fa4b586af9f42af0835090afd4708b5cdea0b607d041c625048`.
  The download package remains `Breather_0.2.0_local-test_arm64.dmg`, SHA-256
  `d3fb45f920b0acca201b9d42ef058d29ca60b2f082927f16a4c7d2bd113ea2d1`.
  The temporary build directory had lost an icon resource, so it was not used
  for installation; the DMG and the installed copy passed signature validation.
  The 37 UI tests were independently rerun and passed before handoff.
- Native visual acceptance remains pending; the user forbids screenshots.
  No Chrome access, Claude invocation, trust approval, automatic first Start,
  merge, or release occurred. This UI follow-up is still local-only source work.

## Empty Hooks list recovery on 2026-12-19

- Read-only checks confirmed all four Breather entries were valid and visible
  to the installed Codex app-server, enabled but untrusted, with no parse
  errors. The installed desktop Hooks view skips fetching when it has no local
  project directory. This installation initially had no registered local
  projects; opening this repository through the official `codex app PATH`
  command added one. User confirmation of the refreshed Hooks screen and
  subsequent authorization is still required; no trust was granted for them.
- Added **List empty?** within the existing connection-card action row and
  **Help → Open Codex project** while waiting for a connection. A native picker
  opens the chosen local directory through the installed app's official CLI;
  no new task prompt, private-state edits, or provider trust overrides.
- Cancelling, launch failure, setup/storage errors, or Not now clear pending
  first Start. Repeated clicks cannot overlap launches. A real ready signal
  during a launch waits for completion; Help recovery never enables monitoring.
  The opener has an eight-second process timeout and only reaps its own child.
- Verification: 213 Node tests (44 UI), 216 Rust tests, strict all-target/all-
  feature Clippy, and Rust formatting passed. These are automated checks,
  not a claim that native visual or real notification acceptance is complete.
- The project opener also checks the installed bundle's exact Codex identity;
  an unrelated, missing, or malformed app is rejected without running a CLI.
  Identity checking and launching both have bounded child-process waits.
- Optimized Apple-silicon application build and local ad-hoc signature checks
  passed. Binary SHA-256:
  `9ee6f138633f0e87c5061e1999c89b736da0e3ee4aad39cb7934b1405523a70e`.
  Verified DMG SHA-256:
  `30fcd6160e931a541bed936510185ccc66b6296a0b9e45239aa689104a3ee816`.
  The new `Breather_0.2.0_local-test_arm64.dmg` is in Downloads. Previous DMGs
  and the redundant repository build cache were moved to Trash for recovery.
  Installation of that build was deferred until Quit and superseded by
  the December 22 build. All three [hosted checks for f999227](https://github.com/zly1203/Breather/actions/runs/50469766386)
  passed.

## Local reinstall and desktop compatibility on 2026-12-22

- The installed desktop app (26.1209.41427, CLI 0.177.4) now puts the Codex
  executable inside CodexCLI.app. Empty-list recovery checks this layout
  first and retains the older flat layout. Both paths must resolve inside
  the verified app's Resources directory. Added two regression tests.
- Local verification passed for 218 Rust tests, 213 Node tests, formatting,
  strict Clippy, repository checks, and an optimized Apple-silicon build.
  Two isolated hook cases timed out during the first concurrent build.
  Both passed individually and in the subsequent full run with unchanged
  timeouts. The hosted checks above cover the previous commit only.
- Verified the DMG and local ad-hoc signature, moved the old app, installer,
  and previous staging copy to Trash, installed the new app and opened it.
  The installed binary matched the mounted image and served authenticated
  status locally. The state, hook configuration and adapter were unchanged.
  This is a local test build. It has not been notarized or published.
  - App binary SHA-256 `2b3fbf353c4fe7a7b2678708f6fbe97083ea51bb9dfb1faf1efbf0d511cd06a5`
  - DMG SHA-256 `5210e4c3b7343d96eb92f0a062491e79ea98ba431bb62e3c6686508fb27df53e`
- Codex listed all four hooks with no errors or warnings. The user subsequently
  saw the list, reviewed the hooks, and reported that monitoring started on
  returning to Breather without a separate Start. Activity reached the app.
  Diagnostics confirm activation but do not record individual clicks.
  The [hosted checks for e91272e](https://github.com/zly1203/Breather/actions/runs/51065093401) passed.

## Separate connection and first Start on 2026-12-22

- Supersedes the December 18–19 pending Start behavior. **Connect Codex** opens
  the guide only. A verified signal restores the slider and shows **Ready to
  start**. Only **Start monitoring** saves the selected level and enables first
  use. The two controls share a visual position but use separate elements to
  prevent a delayed Connect click from becoming a Start.
- No automatic start on refresh, settings load, or project selection.
  Existing enabled and paused preferences are retained. The preview now
  opens on first connection and can simulate readiness without live hooks.
- All 215 Node tests passed, including 46 UI tests. Verified repository
  checks, the served preview assets, an optimized Apple-silicon build,
  its ad-hoc signature and DMG integrity. Native backend and hook code are
  unchanged from the previous build. Native first use still needs a clean
  profile to verify the full flow without resetting an existing user's data.
- Updated and restarted the local test app. The previous app and DMG are
  recoverable in Trash. State, history, monitoring preference and Codex hooks
  were unchanged across the upgrade. The new process served authenticated
  status on loopback. A normal macOS termination recorded a clean exit but
  kept the current work block open across restart. Verify time accounting for
  missing terminal events during downtime as part of the restart checks.
  - App binary SHA-256 `e6355be8d699076ef55f86d7e22be8f2fcb074a3d74b9868d27146024097154c`
  - DMG SHA-256 `3ae23f61b86141190cdd41cdc04af635477948d9b90a032393f4458ac1f2c2ad`

## Close-out sequence and acceptance criteria

1. **Current implementation checkpoint:** the December fixes and checks above
   are complete. Preserve this checkpoint; do not confuse an earlier
   installed app or old test count with this snapshot.
2. **Codex-first acceptance:** confirm the repaired hosted checks pass, then
   perform native acceptance with the user. Do not
   launch Claude, change its live settings, or require it for testing. Preserve
   its existing compatibility code; mixed-provider live acceptance is deferred.
   - One shared fatigue engine, with small provider-specific lifecycle adapters
     and provider-namespaced anonymous IDs. No transcript parsing.
   - Codex uses `turn_id`; Claude uses `prompt_id`. Codex connection must
     distinguish configuration, required Hook trust, and observed events.
   - Interrupt/session end closes matched activity without creating a reminder.
     Missing terminal events, including some errors, use the safety cap. Verify
     the installed provider's events rather than claiming all failures are observable.
   - Check current automatic-submit behavior, long background tasks, sleep/wake,
     and user absence. Do not advertise human-only counts or precise attention
     time without reliable signals. Keep this gap explicit instead of silently
     discarding the research model.
   - Cloud-orchestrated Codex, remote-only Claude, other editors, accounts,
     telemetry, billing, and a generalized adapter framework are deferred.
   - Pass a real Codex submit/complete/cancel cycle and parallel local tasks;
     paused or untrusted integration must not claim active collection. Review
     hook trust explicitly with the user. No live Claude testing in this phase.
3. **Signed beta and release:** run hosted checks, finish the release gates
   below, then test with 5–10 people for 3–5 working days. Ask whether setup
   worked, reminders were well timed, and they want to keep it running. Collect
   voluntary feedback and explicitly shared diagnostics; do not add accounts
   or remote analytics just to run the beta. Publish only after blockers close.

The next product task after green hosted checks is step 2's live Codex
acceptance. Do not add unrelated features before this loop
is working and testable. Completing step 1 alone is not public-release readiness.

## Not released yet

- The public baseline was verified on GitHub: [v0.1.0](https://github.com/zly1203/Breather/releases/tag/v0.1.0),
  published April 21, 2026, with `Breather_0.1.0_universal.dmg`. No 0.2.0 release
  or new installable bundle has been published. A source checkpoint or pull
  request is not an app update and does not replace an installed copy.
- Obtain and configure the Developer ID Application identity and notarization
  credentials; no secret belongs in this repository.
- Retain `com.breather.dev` for upgrade continuity; verify Developer ID
  identity and the upgrade path on both architectures before distribution.
- Produce and verify a signed, notarized, stapled universal candidate on clean
  Intel and Apple silicon Macs.
- Complete every human gate in RELEASE.md, including upgrade, failure,
  privacy, concurrency, soak, support, and rollback checks.
- Run a small private beta before publishing release notes and artifacts.
- Remove the unreleased notice after the new release is available.
