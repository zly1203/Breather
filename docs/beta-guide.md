# Breather 0.2.0 · Private beta

## Invitation

Would you try Breather for 3–5 working days? It sits in your Mac menu bar
and suggests a break between Codex replies. I’d love to know whether you
could get started on your own, whether the timing felt right, and whether
you’d keep it running. You can stop at any time. No need to change how
you work or share any of your conversations.

## Getting started

You’ll need a Mac and a local Codex task with hook support. Cloud-only
tasks won’t work. If your workplace restricts hooks, check before installing.

1. Use only the signed, Apple-notarized DMG from the maintainer’s
   invite-only download. Don’t forward the link or installer.
   Skip unsigned or local test builds. If macOS blocks the app, stop and
   contact the maintainer. Don’t bypass the warning.
2. Quit any previous copy. Drag **Breather** into Applications, then open
   it from there. Click the leaf in the menu bar.
3. On first launch Breather adds four local Codex hooks. Click **Connect Codex**
   for instructions. In **Codex → Settings → Hooks** (CLI:
   `/hooks`), review and trust **only** the four entries pointing to
   `.breather/codex.sh`. If the list is blank, use **List empty?** to
   open a local project and reload the list.
4. Send a message in a local task and let the reply finish. **Ready to start**
   means connected, not recording. Click **Start monitoring**. Your next
   message should count once. Existing testers keep their Start or Pause choice.

## During the week

- **First day:** Try **Help → Test notification**. Check that you actually
  see a banner or a notification in Notification Center.
- **Next few days:** Work as usual. Try pausing and resuming in Help. If
  two projects finish together, watch for duplicate reminders. No need
  to work longer just to trigger one.
- **Last day:** Reply to your invitation: Was setup clear? How did the timing
  feel? Would you keep Breather? “No reminders” is useful feedback too.

If you can’t pause, get repeated alerts, see lost data or unexpected settings
changes, or hit a repeatable crash, quit Breather and tell the maintainer
right away. Don’t try to reproduce an incident with sensitive data.

## Quick questions

**No reminder yet?** The first check-in targets about 45 active minutes by
default, 25 at **More often** or 60 at **Less often**. These aren’t deadlines.
Breaks and work patterns affect timing, and Breather waits for a reply to
finish. Check **Help → Codex connection** and your Mac’s notification and
Focus settings.

**What’s being counted?** Overlapping work counts once for time. Each
accepted submission can count separately, including automatic continuations.
These are estimates of Codex activity, not measurements of your attention.

**What should I share?** A short description, the build shown in Help,
your macOS version and Mac chip are enough. **Help → Feedback** lets you
review an optional summary. GitHub issues are public. Never post prompts,
replies, paths, logs, configuration files, credentials or beta links.
Report security concerns [privately](https://github.com/zly1203/Breather/security/advisories/new).

**How do I leave?** In Help, turn off **Start at login** if enabled and
choose **Disconnect Codex**. Confirm and wait for removal. If you also
want to erase activity, choose **Delete local history**. Then quit Breather
and move the app to the Trash.
See [removal help](../SUPPORT.md#repair-and-removal) and [privacy](../PRIVACY.md).
