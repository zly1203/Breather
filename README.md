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

> **Development status — unreleased:** The explicit Start step,
> dual Claude hooks, and global active-time model described below are
> implemented in the current development snapshot. The downloadable
> v0.1.0 release does not contain these changes yet.

---

## Requirements

macOS 10.15 (Catalina) or later. Claude Code must be installed
for the hook to do anything; if it isn't, Breather will still run,
it'll just have nothing to listen to.

## Install

1. Download the latest `Breather_*.dmg` from [Releases](https://github.com/zly1203/Breather/releases).
2. Open it and drag **Breather** to `/Applications`.
3. Paste this once in Terminal (it clears the "unidentified developer" quarantine flag that macOS adds to downloaded apps):

   ```
   xattr -cr /Applications/Breather.app
   ```

4. Launch Breather from Applications. It safely installs exactly one
   UserPromptSubmit hook and one Stop hook while preserving other Claude
   hooks. Running Claude Code sessions pick up the change automatically.
5. Wait for **Ready to monitor**, choose the reminder sensitivity, then
   click **Start monitoring**. Events are acknowledged but not recorded
   before Start.

After the first Start, Breather resumes monitoring automatically on later
launches. The header says **Monitoring · Active** while Claude is working
and **Monitoring · Waiting** between turns.

### If you don't see the confirmation notification

macOS sometimes skips the initial permission prompt for unsigned
apps. Open **System Settings → Notifications**, scroll to
**Breather**, and switch "Allow notifications" on.

## Uninstall

1. Drag `Breather.app` from Applications to the Trash.
2. If you installed the CLI from a local package, run `breather uninstall`.
   It removes only Breather's Hook and keeps your history.

Without the CLI, delete only `~/.breather/hook.sh`, then edit
`~/.claude/settings.json` and remove only Hook handlers whose `command`
points to that file. Leave other handlers in the same group untouched.
This keeps `~/.breather/state.json`, which contains your history.

Delete `~/.breather/state.json` separately only if you also want to erase
your history.

---

## Three moods

| 🍵 Tea cup | 💡 Desk lamp | 🐱 Sleepy cat |
|:---:|:---:|:---:|
| Not working | Focused | Time to rest |

The slider tunes how sensitive Breather is. **Less** means it stays
quiet longer; **More** means it'll notice fatigue sooner. Changes apply
to the current work period as soon as the UI says **Applied now**.

Under the hood, Breather tracks five dimensions of fatigue: session
length, today's total, prompting pace, break debt, and time of day.
When the combined score crosses your threshold, it picks a gentle
message after Claude finishes a reply, when it is least likely to
interrupt you.

If you use several Claude windows or projects, Breather still sees one
person doing one body of work. Overlapping work time is counted once,
while every prompt you deliberately send still counts as an interaction.
A pause of five minutes gives your continuous-fatigue score a reset;
thirty minutes closes the work block in history.

Breather does not read your prompts, replies, project paths, or transcripts.
The hooks send only the event type and short one-way identifiers used locally
to pair a submitted prompt with its completion.

---

## Questions or issues

Found a bug, want to suggest a different reminder, or just have a
question? [Open an issue](https://github.com/zly1203/Breather/issues).

## Background

- [Origin story](./CONTEXT.md): why this exists
- [Product requirements](./PRD.md): the thinking behind the design
- [Development status](./STATUS.md): what is implemented and what remains

## License

[PolyForm Noncommercial 1.0.0](./LICENSE). Free for personal,
educational, and research use. For commercial use, open an issue
on GitHub to get in touch.
