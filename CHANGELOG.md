# Changelog

All notable user-facing changes are recorded here. Dates refer to publication,
not development snapshots.

## 0.2.0 - Unreleased

### Added

- A conditional empty-Hooks recovery action opens a user-selected local project
  in the installed Codex app, without sending a prompt or granting hook trust.
- Codex-first desktop connection, with an explicit hook-review gate and a
  fresh verified local signal before setup is shown as ready.
- Codex Submit/Stop, Interrupt, and SessionEnd handling with provider-separated
  identifiers, strict turn matching, and bounded out-of-order deduplication.
- Codex-only setup/repair/disconnect; the desktop entrypoints do not invoke
  Claude, inspect its settings, or install its hooks. Legacy code is retained.
- Explicit first-use Start and automatic resume on later launches.
- Visible monitoring and Claude Hook setup status with safe retry.
- A matching soft paper-textured illustration for connection/storage issues.
- A compact Help panel for durable Pause/Resume, launch-at-login, notification
  testing, Claude repair/disconnect, private diagnostics export, and separate
  local-history deletion.
- Global active-time accounting across concurrent Claude projects.
- Submit-based interaction density and atomic duplicate-reminder prevention.
- Versioned, crash-resistant state and settings persistence.
- Seven-day, size-bounded local technical diagnostics with explicit preview
  and create-new export; reports are never uploaded automatically.
- Release-candidate CI for universal macOS builds, signing, notarization,
  checksums, and build-provenance attestation.
- Privacy, security, support, and maintainer release documentation.

### Changed

- **Connect Codex** opens setup instructions. After a verified signal, Breather
  shows **Ready to start**. Activity recording begins only when you click
  **Start monitoring**. You can keep the default reminder strength. Returning
  users keep their existing monitoring or pause preference.
- Stabilized compact dashboard sizing and preserved the 28px bottom inset
  without changing artwork, fonts, palette, or the 320×420 no-scroll window.
- A single Monitoring label replaces On/Active. The slider reads Remind me /
  Less often / More often; adjustment feedback is brief, with no permanent Saved
  label. Session labels clarify statistic scope.
- Failed pauses lead with the outcome and action: paused now, keep Breather open
  because reopening may resume monitoring. General history issues are not
  mistaken for a lost pause. Help labels shared persistence as Local storage.
- Transient refresh failures retain the last successful readings; older reads
  cannot overwrite a newer pause state.
- Help has a larger click target and readable, wrapping feedback.
- Maintainer CI uses Node 24; the fallback developer CLI requires Node 22+.
- Test discovery is limited to the test directory so concurrent Cargo builds
  cannot make Node discover disappearing native build artifacts.
- Hosted checks use the supported Intel macOS runner pool and an advisory
  parser compatible with the current database. All existing checks remain.
- Claude integration now uses one UserPromptSubmit and one Stop hook.
- Five minutes of complete inactivity restores continuous fatigue while thirty
  minutes closes the work block in history.

### Fixed

- Empty-list recovery recognizes the current desktop app's embedded Codex CLI
  as well as the previous executable location.
- Codex event parsing now preserves invalid-character boundaries consistently
  across macOS versions instead of silently normalizing malformed identifiers.
  Known older Breather hook scripts upgrade safely without replacing user edits.
- Pause and Disconnect invalidate queued fatigue and summary notifications,
  including a quick Pause/Resume and a failed preference save. History deletion
  cancels reminders queued from the deleted activity. Notifications already
  submitted to macOS may still be displayed by the operating system.

### Security

- Updated vulnerable Rust dependencies and added bounded JSON parser regressions;
  the locked dependency audit no longer reports the ten blocking matches.
  Informational maintenance warnings remain tracked in STATUS.md.
- Hook payloads exclude prompts, responses, paths, and transcripts.
- Local request authentication and allowlisted diagnostics protect activity
  signals and support reports.
