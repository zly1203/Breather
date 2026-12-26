# Breather release guide

This guide makes a release deliberate and reversible. CI may build and attest a
candidate, but no workflow in this repository creates a tag, publishes a
GitHub Release, or modifies an Apple account.

## One-time maintainer setup

See the [read-only release dashboard](tools/pulse/README.md) for notification
setup and the separate website launch steps. No user database is required.

1. Join the Apple Developer Program and create a **Developer ID Application**
   certificate for distribution outside the Mac App Store.
2. Export the certificate and private key as a password-protected `.p12`, then
   base64-encode it for GitHub Actions.
3. Create an app-specific Apple ID password for notarization.
4. Create a protected GitHub Environment named `macos-release`. Allow only
   the `main` branch (no tags), require manual approval and verify those rules
   before adding secrets. Store these as **environment secrets only**, never
   repository-wide secrets. The `macos-internal` environment needs none:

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
6. Enable and test GitHub private vulnerability reporting. Check that the
   public bug form works. The maintainer is `zly1203`; verify the legal name
   shown by the signing certificate before sending anyone a build.
7. Preserve [LICENSE](LICENSE). [INDIVIDUAL-USE.md](INDIVIDUAL-USE.md) grants
   additional free individual use of 0.2.x, including while doing paid work.
   It is not a team deployment grant. Revisit its version scope for 0.3.
   Ship both notices and the [Outfit license](ui/fonts/OFL.txt) in the app.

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

1. Choose a numeric `X.Y.Z` version. Update all four version declarations together:
   `package.json`, `package-lock.json`, `src-tauri/Cargo.toml`, and
   `src-tauri/tauri.conf.json`. Refresh the root package entry in Cargo.lock.
2. Update `CHANGELOG.md`, `STATUS.md`, user-facing screenshots when needed, and
   the privacy notice if data handling changed.
   Keep the bundle identifier `com.breather.dev` stable for upgrades.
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

After merging the workflow, run **Build macOS release candidate** manually.
For signing, select protected `main`, check the commit SHA before approving
the environment, and enter the declared version. There are two checkboxes:

| Sign and notarize | Upload signed candidate | Result |
| --- | --- | --- |
| Off | Off | Internal unsigned packaging check. No download. |
| Off | On | Rejected before building. |
| On | Off | Signed rehearsal with Apple. No download. |
| On | On | Verified signed DMG and SHA-256 checksum available to repository readers for 14 days. |

**A public repository artifact is not a private beta.** Leave upload off until
public access to that exact candidate is acceptable. Upload also creates a
build-provenance attestation. Neither checkbox creates a release or tag.

The workflow removes the temporary certificate after import and runs cleanup
even on a failed signing step. It checks the final DMG, mounts it read-only,
and checks the installed notices, version, bundle ID and both CPU architectures.
Signed builds additionally require Developer ID and team, secure timestamps,
hardened app runtime, Gatekeeper acceptance and stapled tickets for app and DMG.
Failed checks prevent upload. Use disposable hosted runners only.

Help and diagnostics show `0.2.0+gh12900500123.1` (run ID and attempt) or
`0.2.0+local<timestamp>`. This identifies a build, not a user. The app version
and tag remain `0.2.0` and `v0.2.0`. Match the suffix to a filename such as
`Breather_0.2.0_universal_signed_gh12900500123.1.dmg`; never distribute an
`internal-unsigned` build. Record the commit SHA, build ID and checksum together.

## Human release gates

Record an owner, date, and evidence link for every item.

### Product and privacy

- [ ] The notices match the version and intended beta users.
- [ ] On first install, click **Connect Codex**. Review only Breather's four
      hooks, send a local message and wait for its matching reply. Confirm
      **Ready to start**, no recorded activity and no automatic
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
- [ ] Test interrupted and incomplete setup, partial hook trust, disabled
      hooks and restart. A submission alone must not count as a working round-trip.
- [ ] Test time boundaries, including first/second checkpoints for More often
      (25/60 min), default (45/100) and Less often (60/130). Check reminders
      only at a completed reply, no duplicate on simultaneous completions.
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
- [ ] App version, Help build ID, filenames, changelog, and proposed tag match.
- [ ] No unexpected outbound request occurs during install, normal use, pause,
      diagnostics export, or uninstall.
- [ ] Right-click → Check for Updates works with a public release and while
      offline. Check that the current, older 0.1, missing asset and malformed
      responses never offer a downgrade or an untrusted URL. A newer
      version requires confirmation before opening its GitHub page.
- [ ] Verify Help → Feedback on a real Mac: copy the displayed summary,
      open the blank form, and check that neither the URL nor the form
      contains any diagnostics. Verify the public template after merge.
- [ ] Previous compatible signed DMG and checksum are retained where available;
      the first Codex release has a withdrawal plan.

## Beta and publication

Use the [private beta guide and FAQ](docs/beta-guide.md) for invitations.
Keep the [release notes and launch post](docs/release-notes-0.2.0.md)
as drafts until their distribution gates pass. Check that a different
public build with the same version can be distinguished from the test build.

For a closed beta, use a signed and notarized build from a trusted Mac or
restricted private build system, verify the same gates, and share it only via
access-controlled downloads. Do not use this public workflow's upload option.
Give the signed candidate to 5–10 consenting testers for at least three days,
preferably a full work week. Stop the rollout for data loss, provider settings
damage, reminder storms, inability to pause, forged local events, private data
in diagnostics, or a reproducible crash in normal use.

After sign-off, approve the public candidate upload. A new run creates a new
binary: repeat the distribution checks for the exact DMG being released.

1. Create an annotated `vX.Y.Z` tag on the reviewed commit.
2. Create a draft GitHub Release and upload only the signed DMG and checksum.
   Keep the names `Breather_X.Y.Z_universal_signed_ghRUN.ATTEMPT.dmg` and
   `SHA256SUMS.txt` unchanged. The in-app check looks for this exact pair.
3. Download the draft asset and repeat checksum and Gatekeeper verification.
4. Add concise release notes, known limitations, privacy changes, and upgrade
   notes, then publish manually.
5. Verify the published asset from a signed-out browser before enabling the
   website download link or updating the README and `STATUS.md`.
6. Confirm GitHub marks the intended stable release as latest. Recheck the
   exact DMG URL on the website, download count on the dashboard, native
   update action and support route. Never point the site to 0.1 as fallback.

Review reports by build, macOS, CPU and Codex version. Collect only voluntary,
reviewed diagnostics. Keep sensitive reports out of the public issue tracker.

## Rollback

If a release is unsafe, disable the website download, warn users on the release
page, and withdraw the affected asset. Keep a private copy and checksum for
investigation. Recommend Pause or Disconnect where appropriate. The old
0.1.0 build is not a Codex fallback. If there is no compatible safe signed
version, publish a fixed higher version. Never overwrite a tag or asset and
never ask users to downgrade state files blindly.
