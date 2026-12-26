# Security policy

## Supported versions

Security fixes are provided for the latest published minor release. Development
snapshots and unsigned release-candidate artifacts are not public distribution
builds.

## Reporting a vulnerability

Please use GitHub's private vulnerability-reporting form:

https://github.com/zly1203/Breather/security/advisories/new

Do not open a public issue for a vulnerability that may expose user data,
credentials, provider configuration, or a way to forge local activity. Include
the Breather version, macOS version and architecture, reproduction steps, and
impact. Do not include real prompts, source code, transcripts, credentials, or
other people's data.

This is a small independent project, not a paid bug-bounty program. Reports
will be acknowledged as capacity permits, coordinated disclosure is
appreciated, and a fix should be published before technical exploitation
details are made public.

## Security design

- Breather binds its Hook receiver only to the local loopback interface.
- Local Hook requests carry a domain-separated HMAC over the exact request,
  with a short timestamp window and bounded one-time nonce replay protection.
  The installation-specific signing secret remains in its private file and is
  never sent to the HTTP listener.
- Hook payloads follow a strict allowlist and exclude work content and paths.
- State and settings writes are atomic and reject unsafe file types and links.
- Codex setup changes preserve unrelated hooks and fail conservatively. Hook
  trust is user-owned; Breather must not grant or bypass it. The current desktop
  build does not invoke Claude setup code or access its configuration.
- Public releases must pass hardened runtime, Developer ID signature, secure
  timestamp, Apple notarization, and stapling.
- Release artifacts include SHA-256 checksums and build-provenance attestation.
- CI checks formatting, lint, tests, dependency changes, advisories, accidental
  credential patterns, package contents, and version consistency.
- CI release credentials must be scoped to the protected release environment,
  never stored in the repository or diagnostic output. Unsigned CI builds
  are not uploaded.

## Boundaries

Breather is not intended to defend against an attacker who already controls
your macOS account or can replace the application, Hook script, or local files.
GitHub, Apple, Codex, Claude Code, and the user's browser are separate systems with
their own security and privacy policies.
