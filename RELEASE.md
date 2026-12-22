# Breather release guide

This guide makes a release deliberate and reversible. CI may build and attest a
candidate, but no workflow in this repository creates a tag, publishes a
GitHub Release, or modifies an Apple account.

## One-time maintainer setup

1. Join the Apple Developer Program and create a **Developer ID Application**
   certificate for distribution outside the Mac App Store.
2. Export the certificate and private key as a password-protected `.p12`, then
   base64-encode it for GitHub Actions.
3. Create an app-specific Apple ID password for notarization.
4. Create a protected GitHub Environment named `macos-release`, require a
   maintainer approval, and add these environment secrets:

   - `APPLE_CERTIFICATE`
   - `APPLE_CERTIFICATE_PASSWORD`
   - `APPLE_SIGNING_IDENTITY`
   - `APPLE_ID`
   - `APPLE_PASSWORD`
   - `APPLE_TEAM_ID`

5. Protect `main`, require the CI jobs, and limit release-workflow approval and
   secret access to trusted maintainers.
   Enable the repository Dependency graph so the dependency-review job can run.
   Keep recovery copies of signing material in a secure credential vault, not
   in the repository, issue tracker, or ordinary cloud drive.
6. Enable GitHub private vulnerability reporting, confirm the public publisher
   name, and replace the placeholder Cargo author before signing the first
   public candidate.
7. Confirm that PolyForm Noncommercial matches the intended audience and
   commercial-use plan. Do not invite workplace use under terms that prohibit
   it without a separate license path and a clear support contact.

The selected certificate must be a Developer ID Application identity. The
workflow verifies the certificate authority in the finished app, so the secret
may contain either the identity name or its certificate hash. Development, Mac
App Store, and ad-hoc signatures are not public-release substitutes.

## Release preparation

The December restart identified new platform-compatibility work. Complete
the Codex-first milestone in [STATUS.md](STATUS.md). Live Claude and mixed-tool
testing are deferred; do not launch Claude as part of this acceptance run.
Do not present this build as mixed-provider support. A passing local unit suite
alone is not evidence of real Codex compatibility or hook trust.

1. Choose a semantic version. Update all four version declarations together:
   `package.json`, `package-lock.json`, `src-tauri/Cargo.toml`, and
   `src-tauri/tauri.conf.json`. Refresh the root package entry in Cargo.lock.
2. Update `CHANGELOG.md`, `STATUS.md`, user-facing screenshots when needed, and
   the privacy notice if data handling changed.
   Confirm the production bundle identifier and public publisher metadata;
   changing either after distribution complicates upgrades and trust prompts.
3. Run:

   ```sh
   # Use Node 24 LTS (developer CLI minimum: Node 22).
   npm ci
   bash tools/ci/repository-policy.sh
   cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
   cargo clippy --manifest-path src-tauri/Cargo.toml --locked --all-targets -- -D warnings
   cargo test --manifest-path src-tauri/Cargo.toml --locked
   npm test
   npm audit --audit-level=high
   ```

   On the current development Mac, the default SDK can be newer than the
   installed linker understands. The 2026-12-14 checks used the installed
   compatible SDK via `SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.5.sdk`.
   This is a local command environment choice, not a hard-coded CI SDK path.

4. Review the full diff. Confirm no release credential, local path, user data,
   generated state, or unrelated provider setting is present.
5. Merge only after CI and human review are complete.

## Build a candidate

Manually run **Build macOS release candidate** from the intended commit.

- `sign_and_notarize: false` checks the pipeline and creates an unsigned test
  artifact. Never give that build to ordinary users.
- `sign_and_notarize: true` fails unless every Apple secret is present. Tauri
  builds a universal Intel + Apple silicon DMG, signs and notarizes it, and the
  workflow verifies both architectures, the code signature, Gatekeeper
  acceptance, and stapled notarization tickets.

For a signed build, the workflow imports the `.p12` into a dedicated temporary
Keychain and removes both the Keychain and certificate file even when the build
fails. It then verifies the Developer ID authority, hardened-runtime flag,
secure timestamp, Gatekeeper acceptance, and stapled notarization tickets.

The workflow copies the DMG into a short-lived artifact, generates
`SHA256SUMS.txt`, and creates a GitHub build-provenance attestation. It does not
publish anything.

## Human release gates

Record an owner, date, and evidence link for every item.

### Product and privacy

- [ ] The public license and commercial-use path match the intended beta users.
- [ ] On first install, click **Connect Codex**, review hooks and send a local
      message. Confirm **Ready to start**, no recorded activity and no automatic
      start after another message or reopening. Click **Start monitoring**
      and confirm the next submission is counted once.
- [ ] Pause, resume, repair, Hook removal, history deletion, and notification
      testing behave as described and do not remove unrelated settings.
- [ ] Prompt, response, transcript, project path, raw ID, and secret absence is
      verified in payloads, state, logs, diagnostics, and network traffic.
- [ ] Reminder thresholds and message pools changed only when intentionally
      reviewed against the research model.
- [ ] Privacy, support, security, and non-medical language matches the build.

### Failure and edge cases

- [ ] Fresh install, upgrade from public 0.1.0, reinstall, and uninstall pass.
- [ ] Two or more projects, simultaneous completions, duplicates, missing IDs,
      out-of-order lifecycle events, and multiple app instances pass.
- [ ] Supported local Codex versions are recorded. Hook trust,
      API failure, interruption, automatic turns, long background work, and
      parallel local tasks behave as documented. Cloud or mixed-provider coverage is not implied.
      Claude is not launched and its configuration is not accessed or modified.
- [ ] Five-, fifteen-, thirty-, and ninety-minute boundaries pass.
- [ ] Sleep/wake, midnight, daylight-saving change, and wall-clock rollback pass.
- [ ] Disk full, permissions failure, malformed JSON, unsafe link/file type,
      crash during persistence, and port collision recover without data loss or
      interference with Codex.
- [ ] Notification denied, Codex absent, untrusted/disabled hooks, offline operation, and
      a missed hot reload have understandable recovery paths.
- [ ] A 24-hour soak with high event volume shows bounded memory, disk, logs,
      and notifications.

### Distribution

- [ ] Signed candidate CI is green and SHA-256 matches the downloaded artifact.
- [ ] `codesign`, `spctl`, and `stapler` verification outputs are attached.
- [ ] The downloaded DMG is tested under quarantine on a clean Intel Mac and a
      clean Apple silicon Mac across the supported OS boundary.
- [ ] App version, About version, filenames, changelog, and proposed tag match.
- [ ] No unexpected outbound request occurs during install, normal use, pause,
      diagnostics export, or uninstall.
- [ ] Previous signed DMG and its checksum remain available for rollback.

## Beta and publication

Give the signed candidate to 5-10 consenting testers for at least three days,
preferably a full work week. Stop the rollout for data loss, provider settings
damage, reminder storms, inability to pause, forged local events, private data
in diagnostics, or a reproducible crash in normal use.

After sign-off:

1. Create an annotated `vX.Y.Z` tag on the reviewed commit.
2. Create a draft GitHub Release and upload only the signed DMG and checksum.
3. Download the draft asset and repeat checksum and Gatekeeper verification.
4. Add concise release notes, known limitations, privacy changes, and upgrade
   notes, then publish manually.
5. Update the README and `STATUS.md` only after the public asset is reachable.

## Rollback

Keep the prior signed DMG available. If a release must be withdrawn, mark it as
affected, point users to the last safe version, and publish a fixed higher
version. Do not overwrite an existing tag or asset and do not ask users to
downgrade state files blindly. Preserve a copy of the affected artifact and
checksums privately for investigation.
