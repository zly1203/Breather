# Breather: Background and Research Notes

> A record of the project's origin and thinking, kept as context for
> future development.

## Origin

A simple observation: time spent using AI tools is rising sharply,
and people need a small tool to remind them to stop and re-engage
with the physical world. The first sketch was a Claude Code plugin
that would nudge the user to rest after a session crossed some time
threshold.

## December 2026 reassessment

Reviewed on 2026-12-14. The original problem still motivates the product, but
the market-gap and measurement assumptions below must not be treated as current
facts. The founder now uses both Claude Code and Codex.

- Claude offers optional daily break reminders and quiet hours across its web,
  desktop, and mobile apps. Its announcement does not establish Claude Code CLI
  coverage. [Official wellbeing controls](https://support.claude.com/en/articles/15672868-set-break-reminders-and-quiet-hours)
- Direct alternatives now include [brb](https://github.com/usebrb/brb), which
  calls users back when Claude finishes, and [Spare Minute](https://spareminute.app/),
  which offers movement while coding agents run. Their existence is verified;
  their adoption and commercial success are not established here.
- Breather's proposed distinction is a small, non-blocking companion with one
  cross-session timeline and no transcript inspection. This is a positioning
  hypothesis to test, not a claim of an uncontested market.
- Agent runtime is not a measurement of human attention. Current Claude
  `UserPromptSubmit` also fires for some automatic turns, without a documented
  author discriminator. Keep existing research-inspired curves, but label
  recorded activity as an estimate and do not claim human-only prompting pace.
  [Claude lifecycle reference](https://code.claude.com/docs/en/hooks#userpromptsubmit)
- Local Codex now exposes lifecycle hooks, but new definitions require user
  trust. Cloud-orchestrated sessions do not run local command hooks. Local
  Codex is the current bounded integration; live acceptance is pending and
  cloud coverage is out of scope.
  [Codex hooks](https://learn.chatgpt.com/docs/hooks),
  [execution scope](https://learn.chatgpt.com/docs/config-file/config-reference)

The release sequence and explicit remaining gaps live in [STATUS.md](STATUS.md).

### Codex-first execution decision (2026-12-14)

The next build prioritizes local Codex. Do not launch Claude, inspect or modify
its live settings, or require it for acceptance testing. Keep its adapter in
source for later compatibility work. The Codex build uses the same research
model, reminder messages, illustrations, typography, and compact layout.
Hook installation, user trust, and an observed local signal are separate steps;
an old Claude Start must never silently consent to Codex collection. Use the
[official lifecycle and trust contract](https://learn.chatgpt.com/docs/hooks),
not transcript parsing or a generalized integration platform.

## Original landscape research (historical)

### Existing products, by layer

**Desktop break reminders (most mature)**

- **Stretchly**: a general-purpose break reminder with idle detection and
  application rules; it does not directly observe Claude lifecycle events.
  [Project](https://github.com/hovancik/stretchly)
- **LookAway**: a Mac break reminder that can defer reminders during
  calls and screen recording. [Product](https://lookaway.com/)
- **DeskBreak**: the closest to a developer-aware tool; suggests breaks
  after git commits.

**VS Code extensions (many, but simple)**

- A dozen or so Pomodoro-style timers, all basically stopwatches.
- **CodeFit**: the most complete (exercise prompts, gamification, team
  leaderboards), but has no awareness of AI usage.

**CLI tools**

- **pomo** (Go, 1.5k stars): terminal Pomodoro, scriptable.
- **Flomo**: computes break length from actual work duration
  (flowmodoro), rather than a fixed 25 minutes.

**Claude Code ecosystem**

- **Health Buddy Skill**: triggers support when the user types
  something like "I'm going crazy"; not a proactive timer.
- The original search found no direct reminder plugin; the December reassessment
  above supersedes that observation.

### Key conclusion

If the core feature is "remind me to rest every so often," pomo,
Flomo, and Stretchly already cover it. Differentiation has to come
from "AI awareness": understanding global active time, deliberate
prompt cadence, and real idle gaps rather than tracking a clock.

## Research-inspired hypotheses: six mechanisms

The following related research inspired the original design. Applying these
mechanisms to AI coding is a hypothesis, not a validated diagnosis or proof
that all six occur together. Lifecycle events cannot measure dopamine,
glutamate, or brain-network activity. The original model and thresholds are
retained for product evaluation; they are not clinically calibrated.

### 1. Dopamine depletion

- **Researchers**: Anna Lembke (Stanford, *Dopamine Nation*);
  Wolfram Schultz (Cambridge).
- **Mechanism**: the pleasure-pain seesaw. Rapid, repeated rewards
  cause neural adaptation; the pleasure hit weakens and the trough
  that follows deepens.
- **In vibe coding**: a feedback loop every 30 to 120 seconds.
  Sessions start exciting and end empty.

### 2. Extended flow states

- **Researchers**: Arne Dietrich (transient hypofrontality hypothesis,
  2003); Limb and Braun (fMRI, 2008).
- **Mechanism**: during flow, the prefrontal cortex (self-monitoring,
  time perception) quiets down.
- **In vibe coding**: AI eliminates the natural interruption points
  that used to break flow, and the very brain region responsible for
  saying "time to stop" is the one that gets turned off.

### 3. Glutamate accumulation

- **Researchers**: Wiehler et al. (2022, *Current Biology*, Paris
  Brain Institute).
- **Mechanism**: sustained high-effort cognitive work raises
  glutamate concentrations in the lateral prefrontal cortex, making
  further cognitive control metabolically expensive.
- **In vibe coding**: continuously evaluating AI output is pure
  System 2 work. The prefrontal cortex becomes overloaded at a
  physical, chemical level.

### 4. Variable-ratio reinforcement (the slot-machine effect)

- **Researchers**: B.F. Skinner; Natasha Dow Schull (NYU,
  *Addiction by Design*).
- **Mechanism**: unpredictable reward timing produces the highest
  response rates. "Near-misses" activate nearly the same brain
  regions as actual wins.
- **In vibe coding**: AI output is good sometimes, bad sometimes.
  "Let me try one more prompt" is functionally "one more spin."

### 5. Default Mode Network (DMN) starvation

- **Researcher**: Marcus Raichle (Washington University, 2001).
- **Mechanism**: the DMN activates when the mind wanders and
  supports creative association and self-reflection. Sustained focus
  suppresses it.
- **In vibe coding**: hours of uninterrupted focus fully suppress
  the DMN, and with it the developer's ability to notice their own
  fatigue.

### 6. Missing stop signals

- **Researcher**: Adam Alter (NYU, *Irresistible*).
- **Mechanism**: addictive technology removes natural stopping
  points (television has an end-of-episode; newspapers have a last
  page; infinite scroll has neither).
- **In vibe coding**: the prompt loop has no natural endpoint.

### How they compound

The original hypothesis was that reinforcement, extended attention, and fewer
natural stopping points could compound subjective strain. These notes explain
why the product offers gentle pauses; they do not establish an individual's
neurological state or validate the scoring formula.

## Key data points

| Source | Finding |
|---|---|
| BCG 2026 (n=1488 US full-time workers) | 14% of AI users reported what the authors call "AI brain fry"; survey evidence, not a validation of Breather. [Primary summary](https://www.bcg.com/publications/2026/ai-for-ceos) |
| K. Anders Ericsson | Even world-class experts cap high-effort cognitive work at 3 to 5 hours per day, ~1 hour per sitting. |
| Ultradian-rhythm hypothesis | Inspired the 90-minute curve. It does not establish a universal optimum for AI coding or Breather's thresholds. |
| METR 2025 | A study of 16 experienced open-source developers and 246 tasks found a 19% slowdown with the tools studied in early 2025; not a current universal result. [Paper](https://arxiv.org/abs/2507.09089) |
| METR 2026 update | The authors expect more speedup with newer tools, but selection effects and parallel-agent time measurement prevent a reliable current estimate. [Update](https://metr.org/blog/2026-02-24-uplift-update/) |
| Wiehler 2022 | A full day of high-cognition work produces a significant glutamate rise in the prefrontal cortex. |
| Pomodoro research | The scientific support for a fixed 25-minute interval is thin. It may not match individual rhythms. |

## Product direction

- **Positioning**: not another Pomodoro timer. A tool that restores
  the stop signals AI erased.
- **First platform**: Claude Code. Its hooks system provides a clean
  lifecycle to observe.
- **Smart reminders**: driven by interaction density and patterns
  (like detecting slot-machine-style rapid prompting), not a fixed
  timer.
- **Reminder content**: informed by neuroscience. Tells the user
  what's actually happening rather than repeating "time to rest."
- **Local-only**: state lives on disk, no server, no pricing, open
  source.

## Current product decisions

These decisions preserve the research foundation without turning the
product into a surveillance system or a project-management tool:

- **One person, one timeline.** Multiple Claude windows and projects share
  one global active-time model. Overlapping work is counted once.
- **Count starts, not completions.** An accepted Submit counts once; clustered
  completions do not inflate density. Current providers can also start turns
  automatically, so this is not yet a verified human-only intent measure.
- **Rest and history are separate concepts.** Five idle minutes reset
  continuous fatigue; thirty idle minutes close the work block in history.
- **Private by construction.** Breather never reads or sends prompts,
  responses, project paths, or transcripts. Short one-way identifiers are
  used locally only to pair lifecycle events.
- **The user starts it.** Hook setup is automatic, but activity is not
  recorded until the user confirms sensitivity and clicks Start monitoring.
  Later launches resume automatically, and sensitivity changes apply live.
- **Research constants stay recognizable.** The 90-minute session curve,
  cumulative-day bands, prompting-density windows, break quality, time-of-day
  weighting, and the existing reminder message pools remain the core model.

## Core references

- Lembke, A. (2021). *Dopamine Nation*. Dutton.
- Wiehler, A. et al. (2022). *Current Biology*, 32(16), 3564-3575.
- Dietrich, A. (2003). *Consciousness and Cognition*, 12(2), 231-256.
- Ericsson, A. and Pool, R. (2016). *Peak*. Houghton Mifflin.
- Alter, A. (2017). *Irresistible*. Penguin.
- Bedard, J. et al. (2026). When Using AI Leads to "Brain Fry." *HBR*.
- Csikszentmihalyi, M. (1990). *Flow*. Harper and Row.
- Schultz, W. (2016). *Dialogues in Clinical Neuroscience*, 18(1), 23-32.
- Schull, N.D. (2012). *Addiction by Design*. Princeton University Press.
