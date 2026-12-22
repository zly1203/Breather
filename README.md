# Breather

> A quiet reminder that you're still human.

Coding with AI is fast. Maybe too fast.

The old breaks are gone. The compile waits, the pauses between
typing, the moments you'd get up to grab water while the tests ran.
When Claude Code finishes in ninety seconds, you don't step away.
You just prompt again. And again. And again.

**Breather** sits quietly in your menubar. It watches your local AI
coding sessions, notices when you've been at it too long, and nudges
you gently to pause. No timers to set. No lock screens. No guilt.
Just a small companion that knows when to speak and when to stay
out of your way.

<p align="center">
  <img src="docs/screenshot-idle.png" width="220" alt="Idle: tea cup">
  <img src="docs/screenshot-focused.png" width="220" alt="Focused: desk lamp">
  <img src="docs/screenshot-tired.png" width="220" alt="Tired: sleepy cat">
</p>

> **Development status - 0.2.0 in development, not yet released:** The explicit Start step,
> Codex-first local integration, and global active-time model described below are
> implemented in the current development snapshot. The downloadable public
> v0.1.0 release does not contain these changes yet. See [STATUS.md](STATUS.md)
> before testing a build. Current desktop development targets Codex only;
> the legacy Claude adapter is retained but is not activated by the app.

---

## Requirements

Intel Macs require macOS 10.15 Catalina or later. Apple silicon Macs
require macOS 11 Big Sur or later. A local Codex version supporting
UserPromptSubmit, Stop, Interrupt, and SessionEnd hooks is required.
Cloud-orchestrated tasks are not covered by this local integration.

## Install

1. After 0.2.0 is published, download its signed universal
   `Breather_*.dmg` from [Releases](https://github.com/zly1203/Breather/releases).
2. Open it and drag **Breather** to `/Applications`.
3. Launch Breather from Applications. It installs its four local Codex hooks
   while preserving unrelated hooks. It does not launch Claude or change
   Claude settings.
4. Click **Connect Codex** for instructions. In Codex, open **Settings → Hooks**
   (CLI: `/hooks`), review the four entries pointing to `.breather/codex.sh`,
   then send a message in a local task to confirm the connection.
5. When Breather says **Ready to start**, keep the default or adjust the
   reminder slider. Click **Start monitoring** to begin. The message used for
   setup does not count as activity. If you already see **Ready to start**,
   you can skip the connection guide.

Do not bypass Gatekeeper with `xattr -cr`. Unsigned workflow artifacts are
for internal testing, not public installation. The public v0.1.0 download is
an older implementation; 0.2.0 remains unreleased until its signed candidate
passes the [release checklist](RELEASE.md).

After the first Start, Breather resumes monitoring automatically on later
launches unless you explicitly paused or disconnected it. The header says
**Monitoring** while connected and enabled, whether Codex is working or between turns,
and **Paused** after you pause. **Help** contains Pause/Resume, notification testing, Codex
repair/disconnect, launch-at-login, private diagnostics export, and separate
history deletion controls. A fresh app launch waits for a new local signal to
confirm the connection. Hook installation alone never bypasses Codex's trust
review. See the [official hook guide](https://learn.chatgpt.com/docs/hooks).

### If you don't see the confirmation notification

macOS sometimes skips the initial permission prompt for unsigned
apps. Open **System Settings → Notifications**, scroll to
**Breather**, and switch "Allow notifications" on.

## Uninstall

Use **Help → Disconnect Codex** before dragging the app to the Trash. It
removes only Breather's Codex hooks and keeps unrelated settings and local
history. The disconnected state survives restart; only an explicit reconnect
installs the Hooks again. History deletion is a separate action. If the app was
already removed, reinstall the same signed build and disconnect first. The
legacy developer CLI manages Claude only, not this Codex connection. See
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
message after Codex finishes a reply, when it is least likely to
interrupt you.

If you use several Codex tasks or projects, Breather still sees one
person doing one body of work. Overlapping work time is counted once,
while accepted submission events count as interactions.
A pause of five minutes gives your continuous-fatigue score a reset;
thirty minutes closes the work block in history.

These are estimates of observed tool activity, not measurements of human
attention or medical fatigue. Automatic continuations can also emit submission
events. An Interrupt or SessionEnd settles the matching activity without a
reminder. If an ending event is missing, a 30-minute safety cap prevents an
unbounded timer. Long autonomous runs and work while away still need live
acceptance testing. Claude-only history is preserved, but moving to this
Codex-first build requires a new explicit Start.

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
