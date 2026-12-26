# Breather

> A quiet reminder that you're still human.

Coding with AI is fast. Maybe too fast.

The old breaks are gone. The compile waits, the pauses between
typing, the moments you'd get up to grab water while the tests ran.
When Codex finishes a reply, you don't step away.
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
   trust **only** those four, then send a message in a local task. Wait for
   the reply to finish so Breather can confirm both ends of the same turn.
5. When Breather says **Ready to start**, keep the default or adjust the
   reminder slider. Click **Start monitoring** to begin. The message used for
   setup does not count as activity. If you already see **Ready to start**,
   you can skip the connection guide.

Do not bypass Gatekeeper with `xattr -cr`. Unsigned CI builds stay on
the build runner. The public v0.1.0 download is
an older implementation; 0.2.0 remains unreleased until its signed candidate
passes the [release checklist](RELEASE.md).

After the first Start, Breather resumes monitoring automatically on later
launches unless you explicitly paused or disconnected it. The header says
**Monitoring** while connected and enabled, whether Codex is working or between turns,
and **Paused** after you pause. **Help** contains Pause/Resume, notification testing, Codex
repair/disconnect, launch-at-login, private diagnostics export, and separate
history deletion controls. A fresh app launch waits for one complete local turn to
confirm the connection. Hook installation alone never bypasses Codex's trust
review. See the [official hook guide](https://learn.chatgpt.com/docs/hooks).

### If you don't see a reminder

Use **Help → Test notification**. Successful submission does not guarantee
a visible banner. Check **System Settings → Notifications → Breather** and
Focus settings. Reminders depend on activity, not just time since launch.

## Uninstall

Turn off login launch if enabled. Use **Help → Disconnect Codex**, wait
for confirmation, then quit Breather before moving it to the Trash. Disconnect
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

The **Remind me** slider sets a target for the first gentle check-in:
60 minutes of continuous activity at **Less often**, 45 by default, or
25 at **More often**. Breather waits for a Codex reply to finish.
If you're still interacting steadily, the next gentle check-in targets
another 70, 55, or 35 minutes respectively. Signs of fatigue can bring
a reminder forward. Rest reminders are spaced at least 30 minutes apart
within a work block.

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
Five minutes with all tasks idle resets continuous work for reminders,
but **This session** still shows the whole block. Thirty idle minutes
closes the block in history.

These are estimates of observed tool activity, not measurements of human
attention or medical fatigue. Automatic continuations can also emit submission
events. An Interrupt or SessionEnd settles the matching activity without a
reminder. If an ending event is missing, a 30-minute safety cap prevents an
unbounded timer. Long autonomous runs and work while away still need live
acceptance testing. Claude-only history is preserved, but moving to this
Codex-first build requires a new explicit Start.

Breather does not save your prompts, replies, project paths, or transcripts.
Its local hook discards content and forwards only the provider, event type
and short one-way identifiers used locally
to pair a submitted prompt with its completion. Each local request is signed
with a short-lived proof; the private installation secret is never sent to the
HTTP listener.

There is no account, advertising, remote analytics, crash upload, or session
replay in the 0.2.0 candidate. To check GitHub for updates, right-click the
menu bar icon and choose **Check for Updates…**. There is no background
update check. Read the full [privacy notice](PRIVACY.md).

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
- [Maintainer dashboard](./tools/pulse/README.md): downloads, feedback and checks
- [Changelog](./CHANGELOG.md): user-visible changes by version

## License

Breather 0.2.x is **free for individuals**, including personal use at work
and on paid client projects. See the [individual permission](INDIVIDUAL-USE.md).
The [PolyForm Noncommercial 1.0.0 license](LICENSE) remains available.
For team deployment or redistribution beyond these terms, contact
[zly1203](https://github.com/zly1203/Breather/issues).
Outfit is distributed under its [own font license](ui/fonts/OFL.txt).
