# Development status

- Snapshot: 2026-08-14
- Release state: unreleased development checkpoint based on v0.1.0
- Declared package, Cargo, and Tauri versions: 0.1.0

## Implemented in this checkpoint

- Explicit first-use Start gate with setup status and safe retry.
- Automatic monitoring resume after the user's first Start.
- Exactly one UserPromptSubmit and one Stop Hook, hot-loaded by running
  Claude Code sessions.
- Privacy-minimized local payloads with no prompt, reply, project path, or
  transcript content.
- One global active-time timeline across multiple Claude windows and projects.
- Submit-only interaction and density accounting, with idempotent lifecycle
  events and atomic reminder claims.
- Five-minute restorative breaks and thirty-minute history boundaries.
- Versioned, forward-safe, atomic local state persistence and conservative
  configuration migration.
- A 320×420 no-scroll UI with visible monitoring state, live sensitivity
  feedback, failure rollback, and accessible Start controls.

## Verification at the checkpoint

- Rust tests: 122 passed.
- Node tests: 113 passed.
- Clippy with warnings denied: passed.
- JavaScript and shell syntax checks: passed.
- Git diff and scoped Rust formatting checks: passed.
- Chromium checks covered onboarding, dashboard states, retry, rapid slider
  changes, failed saves, local-storage fallback, and the 320×420 layout.
- A local Apple-silicon app build was signed ad hoc, installed, and smoke-tested.

## Not released yet

- The public v0.1.0 GitHub release is still the previous implementation.
- Choose and apply the next version number before publishing.
- Produce and verify a fresh universal release artifact.
- Complete signing/notarization decisions and publish release notes.
- Remove the unreleased notice after the new release is available.
