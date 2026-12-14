# Breather

> A quiet reminder that you're still human.

Coding with AI is fast. Maybe too fast.

The old breaks are gone. The compile waits, the pauses between
typing, the moments you'd get up to grab water while the tests ran.
When Claude Code finishes in ninety seconds, you don't step away.
You just prompt again. And again. And again.

**Breather** sits quietly in your menubar. It watches your Claude
Code sessions, notices when you've been at it too long, and nudges
you gently to pause. No timers to set. No lock screens. No guilt.
Just a small companion that knows when to speak and when to stay
out of your way.

<p align="center">
  <img src="docs/screenshot-idle.png" width="220" alt="Idle: tea cup">
  <img src="docs/screenshot-focused.png" width="220" alt="Focused: desk lamp">
  <img src="docs/screenshot-tired.png" width="220" alt="Tired: sleepy cat">
</p>

> **Development status - 0.2.0 in development, not yet released:** The explicit Start step,
> dual Claude hooks, and global active-time model described below are
> implemented in the current development snapshot. The downloadable public
> v0.1.0 release does not contain these changes yet. See [STATUS.md](STATUS.md)
> before testing a build.

---

## Requirements

Intel Macs require macOS 10.15 Catalina or later. Apple silicon Macs
require macOS 11 Big Sur or later. Claude Code must be installed for the
Hook to do anything; if it isn't, Breather will still run, but it will have
nothing to listen to.

## Install

1. After 0.2.0 is published, download its signed universal
   `Breather_*.dmg` from [Releases](https://github.com/zly1203/Breather/releases).
2. Open it and drag **Breather** to `/Applications`.
3. Launch Breather from Applications. It safely installs exactly one
   UserPromptSubmit hook and one Stop hook while preserving other Claude
   hooks. Running Claude Code sessions pick up the change automatically.
4. Wait for **Ready to monitor**, choose the reminder sensitivity, then
   click **Start monitoring**. Events are acknowledged but not recorded
   before Start.

Do not bypass Gatekeeper with `xattr -cr`. Unsigned workflow artifacts are
for internal testing, not public installation. The public v0.1.0 download is
an older implementation; 0.2.0 remains unreleased until its signed candidate
passes the [release checklist](RELEASE.md).

After the first Start, Breather resumes monitoring automatically on later
launches unless you explicitly paused or disconnected it. The header says
**Monitoring** while enabled, whether Claude is working or between turns,
and **Paused** after you pause. **Help** contains Pause/Resume, notification testing, Claude
repair/disconnect, launch-at-login, private diagnostics export, and separate
history deletion controls.

### If you don't see the confirmation notification

macOS sometimes skips the initial permission prompt for unsigned
apps. Open **System Settings → Notifications**, scroll to
**Breather**, and switch "Allow notifications" on.

## Uninstall

Use **Help → Disconnect Claude** before dragging the app to the Trash. It
removes only Breather's Hooks and keeps unrelated Claude settings and local
history. The disconnected state survives restart; only an explicit reconnect
installs the Hooks again. History deletion is a separate action. If the app was
already removed, reinstall the same signed build and disconnect first; source
developers may instead run the repository's local CLI. See
[SUPPORT.md](SUPPORT.md) for safe recovery and removal paths.

---

## Three moods

| 🍵 Tea cup | 💡 Desk lamp | 🐱 Sleepy cat |
|:---:|:---:|:---:|
| Not working | Focused | Time to rest |

The **Remind me** slider tunes how sensitive Breather is. **Less often**
means it stays quiet longer; **More often** means it'll notice fatigue sooner.
Changes save automatically, with a brief **Updated** confirmation. A failed
adjustment returns to the previous setting. Adjusting the slider while paused
does not restart monitoring; the new level applies when you resume.

A matching plug illustration appears when setup or local storage needs
attention. It is an actionable status, not a fourth fatigue level.

Under the hood, Breather tracks five dimensions of fatigue: session
length, today's total, prompting pace, break debt, and time of day.
When the combined score crosses your threshold, it picks a gentle
message after Claude finishes a reply, when it is least likely to
interrupt you.

If you use several Claude windows or projects, Breather still sees one
person doing one body of work. Overlapping work time is counted once,
while accepted submission events count as interactions.
A pause of five minutes gives your continuous-fatigue score a reset;
thirty minutes closes the work block in history.

These are estimates of observed Claude activity, not measurements of human
attention or medical fatigue. Newer Claude versions can also emit submission
events for automatic work. Long autonomous runs, interruptions, and work while
away need further compatibility validation before a public candidate is ready.
Codex support is planned next; the current build does not record Codex sessions.

Breather does not read your prompts, replies, project paths, or transcripts.
The hooks send only the event type and short one-way identifiers used locally
to pair a submitted prompt with its completion. Each local request is signed
with a short-lived proof; the private installation secret is never sent to the
HTTP listener.

There is no account, advertising, remote analytics, crash upload, or session
replay in the 0.2.0 candidate. Read the full [privacy notice](PRIVACY.md).

---

## Questions or issues

Found a bug, want to suggest a different reminder, or just have a
question? [Open an issue](https://github.com/zly1203/Breather/issues).

## Background

- [Origin story](./CONTEXT.md): why this exists
- [Product requirements](./PRD.md): the thinking behind the design
- [Development status](./STATUS.md): what is implemented and what remains
- [Privacy](./PRIVACY.md): what stays local and what diagnostics exclude
- [Support](./SUPPORT.md): troubleshooting, repair, and safe removal
- [Security](./SECURITY.md): private vulnerability reporting
- [Release guide](./RELEASE.md): maintainer gates and rollback
- [Changelog](./CHANGELOG.md): user-visible changes by version

## License

[PolyForm Noncommercial 1.0.0](./LICENSE). Free for personal,
educational, and research use. For commercial use, open an issue
on GitHub to get in touch.
