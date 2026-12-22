use crate::state::{
    projected_continuous_active_ms, projected_today_active_ms, AppState, SessionState,
    StateManager, MAX_RECENT,
};
use chrono::{Local, Timelike};
use rand::Rng;

const NO_BREAK_BONUS: f64 = 20.0;

// The fatigue-score model replaces the old 3-rule system.
// A single score is computed from 5 dimensions, then compared against
// a threshold derived from the user's intensity slider.

// ── Fatigue Score Computation ────────────────────────────────────────

/// Detailed breakdown of fatigue score by dimension.
#[derive(Debug, Clone)]
pub struct FatigueBreakdown {
    pub session: f64,
    pub cumulative: f64,
    pub density: f64,
    pub break_debt: f64,
    pub late_night: bool,
    pub total: f64,
}

impl FatigueBreakdown {
    /// Return the dominant reason for fatigue (highest contributor).
    pub fn dominant_reason(&self) -> FatigueReason {
        // Late night is special, if multiplier is boosting, it's the most actionable signal.
        if self.late_night && self.total > 0.0 {
            return FatigueReason::LateNight;
        }
        // If duration dominates after three uninterrupted hours, use
        // the more specific no-break copy instead of generic long-session text.
        if self.break_debt >= NO_BREAK_BONUS {
            return FatigueReason::NoBreaks;
        }
        let scores = [
            (FatigueReason::LongSession, self.session),
            (FatigueReason::LongDay, self.cumulative),
            (FatigueReason::RapidPrompting, self.density),
            (FatigueReason::NoBreaks, self.break_debt),
        ];

        scores
            .iter()
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(reason, _)| reason.clone())
            .unwrap_or(FatigueReason::LongSession)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum FatigueReason {
    LongSession,
    LongDay,
    RapidPrompting,
    NoBreaks,
    LateNight,
}

/// Compute the current fatigue score with a per-dimension breakdown.
#[cfg(test)]
pub fn compute_fatigue(state_mgr: &StateManager) -> FatigueBreakdown {
    let now = Local::now();
    compute_fatigue_at(state_mgr, now.timestamp_millis(), now.hour())
}

/// Deterministic fatigue computation used by event processing and boundary
/// tests. `hour` is supplied alongside the timestamp so callers take one
/// coherent clock sample.
#[cfg(test)]
pub fn compute_fatigue_at(state_mgr: &StateManager, now_ms: i64, hour: u32) -> FatigueBreakdown {
    let state = state_mgr.state.lock().unwrap();
    compute_fatigue_from_state(&state, now_ms, hour)
}

fn compute_fatigue_from_state(state: &AppState, now_ms: i64, hour: u32) -> FatigueBreakdown {
    let session = match state.current_session.as_ref() {
        Some(s) => s,
        None => {
            return FatigueBreakdown {
                session: 0.0,
                cumulative: 0.0,
                density: 0.0,
                break_debt: 0.0,
                late_night: false,
                total: 0.0,
            }
        }
    };

    // ① Session duration contribution (exponential curve aligned to ultradian rhythm).
    let continuous_ms = projected_continuous_active_ms(session, now_ms);
    let minutes = continuous_ms as f64 / 60_000.0;
    let session_score = (minutes / 90.0).powf(1.5) * 30.0;

    // ② Cumulative daily work contribution.
    // Credited intervals are already in today.active_ms; this helper adds only
    // the currently running interval, including the correct midnight overlap.
    let today_active_ms = projected_today_active_ms(state, now_ms);
    let today_min = today_active_ms as f64 / 60_000.0;
    let cumulative_score = if today_min < 210.0 {
        0.0
    } else if today_min < 360.0 {
        (today_min - 210.0) / 150.0 * 20.0
    } else if today_min < 480.0 {
        20.0 + (today_min - 360.0) / 120.0 * 15.0
    } else {
        (35.0 + (today_min - 480.0) / 120.0 * 15.0).min(50.0)
    };

    // ③ Density acceleration contribution.
    let density_score = compute_density_acceleration(&session.recent_interactions, now_ms);

    // ④ Time-of-day multiplier.
    let late_night = hour >= 22 || hour <= 4;
    let time_multiplier = match hour {
        0..=4 => 1.5,   // Very late / early morning
        5..=8 => 1.0,   // Early morning, normal
        9..=11 => 0.8,  // Morning peak, lenient
        12..=19 => 1.0, // Normal work hours
        20..=21 => 1.2, // Evening, slightly sensitive
        _ => 1.5,       // 22+, late night, should stop
    };

    // ⑤ Break debt contribution.
    let break_debt_score = compute_break_debt(session, continuous_ms);

    let raw = session_score + cumulative_score + density_score + break_debt_score;
    let total = raw * time_multiplier;

    FatigueBreakdown {
        session: session_score,
        cumulative: cumulative_score,
        density: density_score,
        break_debt: break_debt_score,
        late_night,
        total,
    }
}

const DENSITY_WINDOW_MS: i64 = 10 * 60_000;

/// Density acceleration: compare prompt rate in the last 10 minutes
/// vs the 10 minutes before that. Rising rate = possible anxiety loop.
/// Tracks prompt submissions, not completions or tool calls.
/// Wider window (10 min) smooths out noise from low prompt counts.
fn compute_density_acceleration(interactions: &[i64], now: i64) -> f64 {
    let window_ms = DENSITY_WINDOW_MS;
    // At high volume the bounded history can truncate the older window.
    // An incomplete denominator is not evidence of acceleration.
    if interactions.len() >= MAX_RECENT
        && interactions
            .first()
            .is_some_and(|t| now.saturating_sub(*t) < 2 * window_ms)
    {
        return 0.0;
    }

    let recent = interactions
        .iter()
        .filter(|&&t| {
            let age = now.saturating_sub(t);
            (0..window_ms).contains(&age)
        })
        .count() as f64;

    let previous = interactions
        .iter()
        .filter(|&&t| {
            let age = now.saturating_sub(t);
            (window_ms..window_ms * 2).contains(&age)
        })
        .count() as f64;

    if previous < 2.0 {
        // Not enough history, only penalize if prompting extremely fast.
        // >12 prompts in 10 min = more than one per 50 seconds, genuinely frantic.
        if recent > 12.0 {
            10.0
        } else {
            0.0
        }
    } else {
        let ratio = recent / previous;
        if ratio > 2.5 {
            15.0 // Strong acceleration, likely frustration loop
        } else if ratio > 1.8 {
            8.0 // Moderate acceleration
        } else if ratio < 0.5 {
            -5.0 // Slowing down, good sign
        } else {
            0.0 // Stable
        }
    }
}

/// Break debt: based on time since last real break and break quality.
fn compute_break_debt(session: &SessionState, continuous_active_ms: u64) -> f64 {
    // A real break resets continuous time, so the continuous clock alone
    // tells us if there has been no recovery for over three hours.
    if continuous_active_ms > 180 * 60_000 {
        return NO_BREAK_BONUS;
    }
    let break_duration_min = session
        .last_break_duration_ms
        .map(|duration| duration.max(0) as f64 / 60_000.0)
        .unwrap_or(999.0); // No previous session, no debt.

    let time_since_break_min = continuous_active_ms as f64 / 60_000.0;

    if break_duration_min >= 15.0 && time_since_break_min < 60.0 {
        -15.0 // Good recent break, big relief
    } else if break_duration_min >= 5.0 && time_since_break_min < 120.0 {
        -5.0 // Decent break, some relief
    } else {
        0.0
    }
}

// ── Threshold from Intensity Slider ──────────────────────────────────

/// Map slider value (1–100) to fatigue threshold.
/// Lower threshold = more sensitive = more reminders.
fn threshold_from_intensity(intensity: u8) -> f64 {
    let t = (intensity.clamp(1, 100) as f64 - 1.0) / 99.0; // 0.0 .. 1.0
                                                           // Less(1) = threshold 80, More(100) = threshold 35
    lerp(80.0, 35.0, t)
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

// ── Natural Pause Detection ──────────────────────────────────────────

/// Check if the user is currently in a natural pause (prompt gap > median × 1.5).
/// Retained as a regression test for the original research heuristic. In the
/// Claude-specific runtime, an accepted Stop is the more reliable natural
/// delivery boundary: it means one response has just completed.
#[cfg(test)]
fn is_natural_pause(interactions: &[i64], now: i64) -> bool {
    if interactions.len() < 3 {
        return true; // Not enough data, assume it's fine.
    }

    // Compute median gap between recent interactions.
    let mut gaps: Vec<i64> = interactions
        .windows(2)
        .map(|w| w[1].saturating_sub(w[0]).max(0))
        .collect();
    if gaps.is_empty() {
        return true;
    }
    gaps.sort();
    let median_gap = gaps[gaps.len() / 2];

    // Current gap = time since last interaction.
    let last = *interactions.last().unwrap();
    let current_gap = now.saturating_sub(last).max(0);

    // A "natural pause" is when the current gap is notably longer than usual.
    current_gap > median_gap.saturating_mul(3) / 2
}

// ── Anti-habituation: Jittered Cooldown ──────────────────────────────

/// Minimum cooldown between reminders, with ±15% jitter.
/// Base cooldown scales with intensity: Less = 45 min, More = 30 min.
fn jittered_cooldown_ms(intensity: u8) -> i64 {
    let factor = rand::thread_rng().gen_range(0.85..1.15);
    (base_cooldown_ms(intensity) as f64 * factor) as i64
}

fn base_cooldown_ms(intensity: u8) -> i64 {
    let t = (intensity.clamp(1, 100) as f64 - 1.0) / 99.0;
    (lerp(45.0, 30.0, t) * 60_000.0) as i64
}

fn passes_natural_pause_gate(total: f64, threshold: f64, in_pause: bool) -> bool {
    // Preserve the original 1.4× escape hatch so a seriously elevated score
    // is not held forever by a rapid prompt loop.
    in_pause || total >= threshold * 1.4
}

// ── Public Interface ─────────────────────────────────────────────────

/// Check whether a reminder should fire. Returns the fatigue trigger if so.
/// Two paths can trigger a reminder:
///   1. Gentle check-ins for continuous work with ongoing interaction.
///   2. Fatigue-driven: score exceeds threshold (severity scales with ratio).
///
/// Both share the same cooldown. they never stack.
#[cfg(test)]
pub fn check_fatigue(state_mgr: &StateManager) -> Option<FatigueTrigger> {
    let now = Local::now();
    check_fatigue_at(state_mgr, now.timestamp_millis(), now.hour())
}

#[cfg(test)]
pub fn check_fatigue_at(
    state_mgr: &StateManager,
    now_ms: i64,
    hour: u32,
) -> Option<FatigueTrigger> {
    let state = state_mgr.state.lock().unwrap();
    evaluate_fatigue_reminder(&state, now_ms, hour)
}

fn evaluate_fatigue_reminder(state: &AppState, now_ms: i64, hour: u32) -> Option<FatigueTrigger> {
    let session = state.current_session.as_ref()?;
    let intensity = state.intensity;
    let continuous_ms = projected_continuous_active_ms(session, now_ms);
    let reached_boundary = continuous_ms >= session.check_in_boundary_ms(intensity);
    if session.suppress_reminders_until_idle && !reached_boundary {
        return None;
    }

    // Jitter is sampled once when a reminder is claimed. Older state may have
    // only a timestamp, so use the unjittered base as a migration fallback.
    let cooldown_until = session.reminder_cooldown_until.or_else(|| {
        session
            .last_reminder_time
            .map(|last| last.saturating_add(base_cooldown_ms(intensity)))
    });
    if cooldown_until.is_some_and(|deadline| now_ms < deadline) {
        return None;
    }

    let check_in_due = if let Some(last) = session.last_reminder_time {
        let since_last = now_ms.saturating_sub(last);
        // Even on long days, a negative jitter must not make alerts pile up.
        if since_last < 30 * 60_000 {
            return None;
        }
        // Allow more breathing room after the first check-in. A real break
        // restarts the continuous clock; time away cannot earn a reminder.
        // Old parallel replies alone don't qualify for a gentle follow-up.
        let follow_up = SessionState::first_check_in_ms(intensity) + 10 * 60_000;
        continuous_ms >= follow_up
            && since_last >= follow_up as i64
            && session.recent_interactions.last().is_some_and(|t| {
                *t > last && (0..=DENSITY_WINDOW_MS).contains(&now_ms.saturating_sub(*t))
            })
    } else {
        reached_boundary
    };

    // Prefer a real fatigue signal over generic check-in text.
    let breakdown = compute_fatigue_from_state(state, now_ms, hour);
    let threshold = threshold_from_intensity(intensity);

    if breakdown.total < threshold {
        return check_in_due.then_some(FatigueTrigger {
            severity: Severity::Moderate,
            reason: FatigueReason::LongSession,
        });
    }
    if !passes_natural_pause_gate(breakdown.total, threshold, true) {
        return None;
    }

    // Determine severity for message selection.
    let ratio = breakdown.total / threshold;
    let severity = severity_from_ratio(ratio);

    let reason = breakdown.dominant_reason();

    Some(FatigueTrigger { severity, reason })
}

/// Keep only enough information for a cancelled or failed submission to
/// release its own reservation without overwriting a newer reminder.
pub struct ReminderClaim {
    pub trigger: FatigueTrigger,
    pub claimed_at: i64,
    pub session_start: i64,
    pub previous_last: Option<i64>,
    pub previous_cooldown: Option<i64>,
}

/// Atomically decide and reserve a reminder before releasing the state lock.
/// Concurrent Stop requests can therefore yield at most one claim.
pub fn claim_fatigue_reminder_at(
    state_mgr: &StateManager,
    now_ms: i64,
    hour: u32,
    generation: u64,
) -> Option<ReminderClaim> {
    let mut state = state_mgr.state.lock().unwrap();
    // A Stop may have been accepted immediately before an explicit Pause or
    // Disconnect acquired this same lock. Recheck durable consent while
    // reserving the notification so that old work cannot claim a reminder
    // after the boundary has completed.
    if !state.monitoring_enabled
        || state.selected_provider_disconnected()
        || state_mgr.monitoring_generation() != generation
    {
        return None;
    }
    let trigger = evaluate_fatigue_reminder(&state, now_ms, hour)?;
    let cooldown_until = now_ms.saturating_add(jittered_cooldown_ms(state.intensity));
    let session = state.current_session.as_mut()?;
    let claim = ReminderClaim {
        trigger,
        claimed_at: now_ms,
        session_start: session.start_time,
        previous_last: session.last_reminder_time.replace(now_ms),
        previous_cooldown: session.reminder_cooldown_until.replace(cooldown_until),
    };
    state_mgr.mark_dirty();
    Some(claim)
}

pub fn claim_fatigue_reminder(state_mgr: &StateManager, generation: u64) -> Option<ReminderClaim> {
    let now = Local::now();
    claim_fatigue_reminder_at(state_mgr, now.timestamp_millis(), now.hour(), generation)
}

fn severity_from_ratio(ratio: f64) -> Severity {
    if ratio >= 2.0 {
        Severity::Critical
    } else if ratio >= 1.5 {
        Severity::High
    } else {
        Severity::Moderate
    }
}

/// Decide which character to show, based on the same fatigue model
/// that drives reminders. Keeps the slider meaningful: more sensitive
/// slider = tired character appears sooner.
///
/// Returns: "idle" (no session), "fresh" (fatigue below threshold),
/// or "tired" (fatigue at or above threshold).
pub fn character_state(state_mgr: &StateManager) -> &'static str {
    let now = Local::now();
    character_state_at(state_mgr, now.timestamp_millis(), now.hour())
}

pub fn character_state_at(state_mgr: &StateManager, now_ms: i64, hour: u32) -> &'static str {
    let state = state_mgr.state.lock().unwrap();
    if state.current_session.is_none() {
        return "idle";
    }
    let breakdown = compute_fatigue_from_state(&state, now_ms, hour);
    let threshold = threshold_from_intensity(state.intensity);
    if breakdown.total >= threshold {
        "tired"
    } else {
        "fresh"
    }
}

/// Mark that a reminder was sent, so cooldown starts.
#[cfg(test)]
pub fn mark_reminded(state_mgr: &StateManager) {
    let mut state = state_mgr.state.lock().unwrap();
    let now = Local::now().timestamp_millis();
    let cooldown_until = now.saturating_add(jittered_cooldown_ms(state.intensity));
    if let Some(ref mut session) = state.current_session {
        session.last_reminder_time = Some(now);
        session.reminder_cooldown_until = Some(cooldown_until);
    }
    state_mgr.mark_dirty();
}

#[derive(Debug, Clone)]
pub struct FatigueTrigger {
    pub severity: Severity,
    pub reason: FatigueReason,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Severity {
    Moderate, // Just crossed threshold
    High,     // 1.5× threshold
    Critical, // 2×+ threshold (very long session, late night, etc.)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::ActivityEventKind;
    use chrono::TimeZone;
    use std::path::PathBuf;
    use std::sync::{Arc, Barrier};

    fn manager_with_session(session: SessionState) -> StateManager {
        let manager = StateManager::with_data_dir(PathBuf::from("unused-rules-test-state"));
        let mut state = manager.state.lock().unwrap();
        state.monitoring_configured = true;
        state.monitoring_enabled = true;
        state.current_session = Some(session);
        drop(state);
        manager
    }

    fn session_with_continuous_ms(continuous_active_ms: u64) -> SessionState {
        SessionState {
            continuous_active_ms,
            ..SessionState::default()
        }
    }

    #[test]
    fn threshold_maps_inversely_to_intensity() {
        // Less (intensity 1) should have the highest threshold (least sensitive).
        // More (intensity 100) should have the lowest threshold (most sensitive).
        let low = threshold_from_intensity(1);
        let mid = threshold_from_intensity(50);
        let high = threshold_from_intensity(100);
        assert!(
            low > mid,
            "intensity 1 should have higher threshold than 50"
        );
        assert!(
            mid > high,
            "intensity 50 should have higher threshold than 100"
        );
        assert!((low - 80.0).abs() < 0.5, "intensity 1 should be ~80");
        assert!((high - 35.0).abs() < 0.5, "intensity 100 should be ~35");
    }

    #[test]
    fn threshold_is_monotonic() {
        let mut prev = f64::INFINITY;
        for i in 1..=100u8 {
            let t = threshold_from_intensity(i);
            assert!(
                t <= prev + 0.001,
                "threshold should not increase as intensity rises: {t} at {i}"
            );
            prev = t;
        }
    }

    #[test]
    fn severity_boundaries_are_unchanged() {
        assert_eq!(severity_from_ratio(1.499_999), Severity::Moderate);
        assert_eq!(severity_from_ratio(1.5), Severity::High);
        assert_eq!(severity_from_ratio(1.999_999), Severity::High);
        assert_eq!(severity_from_ratio(2.0), Severity::Critical);
    }

    #[test]
    fn natural_pause_override_ratio_is_unchanged() {
        assert!(passes_natural_pause_gate(0.0, 80.0, true));
        assert!(!passes_natural_pause_gate(111.999, 80.0, false));
        assert!(passes_natural_pause_gate(112.0, 80.0, false));
    }

    #[test]
    fn active_time_projection_drives_session_and_baseline() {
        const NOW: i64 = 10_000_000;
        let manager = manager_with_session(SessionState {
            // A large wall-clock span must not create fatigue by itself.
            start_time: NOW - 10 * 60 * 60 * 1000,
            continuous_active_ms: 44 * 60 * 1000,
            active_ms: 44 * 60 * 1000,
            active_segment_started_at: Some(NOW - 60 * 1000),
            in_flight: vec![crate::state::InFlightTurn {
                started_at: NOW - 60 * 1000,
                ..crate::state::InFlightTurn::default()
            }],
            ..SessionState::default()
        });

        let breakdown = compute_fatigue_at(&manager, NOW, 12);
        let expected = (45.0_f64 / 90.0).powf(1.5) * 30.0;
        assert!((breakdown.session - expected).abs() < 1e-9);
        assert!(check_fatigue_at(&manager, NOW - 1, 12).is_none());
        assert!(check_fatigue_at(&manager, NOW, 12).is_some());
    }

    #[test]
    fn first_check_in_moves_earlier_with_each_slider_step() {
        let mut session = SessionState::default();
        for level in 1..100 {
            assert!(session.check_in_boundary_ms(level) > session.check_in_boundary_ms(level + 1));
        }
        session.last_reminder_time = Some(1);
        for level in [1, 50, 100] {
            assert_eq!(session.check_in_boundary_ms(level), 45 * 60_000);
        }
    }

    #[test]
    fn high_fatigue_can_still_trigger_before_the_first_check_in() {
        let now = Local::now();
        let manager = manager_with_session(session_with_continuous_ms(10 * 60_000));
        manager.set_intensity(100);
        let mut state = manager.state.lock().unwrap();
        state.today.date = now.format("%Y-%m-%d").to_string();
        state.today.active_ms = 600 * 60_000;
        let trigger = evaluate_fatigue_reminder(&state, now.timestamp_millis(), 12).unwrap();
        assert_eq!(trigger.reason, FatigueReason::LongDay);
    }

    #[test]
    fn event_pipeline_honors_grace_but_reaches_baseline_with_overlapping_windows() {
        const START: i64 = 1_750_000_000_000;

        let build_overlapping = |level: u8, duration: i64| {
            let manager = StateManager::with_data_dir(PathBuf::from("unused-overlap-test"));
            {
                let mut state = manager.state.lock().unwrap();
                state.monitoring_configured = true;
                state.monitoring_enabled = true;
                state.intensity = level;
            }
            manager.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some("source-a"),
                Some("turn-a"),
                START,
            );
            manager.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some("source-b"),
                Some("turn-b"),
                START + duration / 3,
            );
            manager.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some("source-c"),
                Some("turn-c"),
                START + duration * 2 / 3,
            );
            let outcome = manager.record_event_at(
                ActivityEventKind::Stop,
                Some("source-c"),
                Some("turn-c"),
                START + duration,
            );
            (manager, outcome)
        };

        for (level, minutes) in [(100, 25), (50, 45), (1, 60)] {
            let duration = minutes * 60_000;
            let (before, outcome) = build_overlapping(level, duration - 1);
            assert!(!outcome.should_check_fatigue, "early at level {level}");
            assert!(check_fatigue_at(&before, START + duration - 1, 12).is_none());

            let (at, outcome) = build_overlapping(level, duration);
            assert!(outcome.should_check_fatigue, "late at level {level}");
            let claim =
                claim_fatigue_reminder_at(&at, START + duration, 12, at.monitoring_generation())
                    .unwrap();
            assert_eq!(claim.trigger.reason, FatigueReason::LongSession);
            assert_eq!(claim.trigger.severity, Severity::Moderate);
        }
    }

    #[test]
    fn slider_changes_apply_to_the_first_check_in_but_do_not_rearm_it() {
        const NOW: i64 = 1_750_000_000_000;
        let manager = manager_with_session(SessionState {
            start_time: NOW - 30 * 60_000,
            continuous_active_ms: 30 * 60_000,
            active_ms: 30 * 60_000,
            last_all_idle_at: Some(NOW),
            ..SessionState::default()
        });
        assert!(check_fatigue_at(&manager, NOW, 12).is_none());
        manager.set_intensity(100);
        assert!(
            claim_fatigue_reminder_at(&manager, NOW, 12, manager.monitoring_generation()).is_some()
        );

        // A short break resets continuous work, not the work block. Even past
        // cooldown, another 25 minutes of light work isn't a new first check-in.
        manager.set_intensity(1);
        manager.set_intensity(100);
        manager.record_event_at(
            ActivityEventKind::UserPromptSubmit,
            Some("source"),
            Some("turn"),
            NOW + 6 * 60_000,
        );
        let end = NOW + 31 * 60_000;
        let stop =
            manager.record_event_at(ActivityEventKind::Stop, Some("source"), Some("turn"), end);
        assert!(!stop.should_check_fatigue, "preserve post-break grace");
        assert!(check_fatigue_at(&manager, end, 12).is_none());
    }

    #[test]
    fn steady_work_gets_a_gentle_follow_up_at_the_selected_pace() {
        const START: i64 = 1_750_000_000_000;
        for (level, expected) in [(100, [25, 60]), (50, [45, 100]), (1, [60, 130])] {
            let manager = manager_with_session(SessionState::default());
            manager.state.lock().unwrap().current_session = None;
            manager.set_intensity(level);
            let mut hits = Vec::new();
            for minute in (5..=expected[1]).step_by(5) {
                let id = minute.to_string();
                let end = START + minute * 60_000;
                manager.record_event_at(
                    ActivityEventKind::UserPromptSubmit,
                    Some("a"),
                    Some(&id),
                    end - 5 * 60_000,
                );
                let stop =
                    manager.record_event_at(ActivityEventKind::Stop, Some("a"), Some(&id), end);
                if stop.should_check_fatigue
                    && claim_fatigue_reminder_at(&manager, end, 14, manager.monitoring_generation())
                        .is_some()
                {
                    hits.push(minute);
                }
            }
            assert_eq!(hits, expected);
        }
    }

    #[test]
    fn background_replies_and_time_away_do_not_earn_a_gentle_follow_up() {
        const NOW: i64 = 1_750_000_000_000;
        let manager = manager_with_session(SessionState {
            last_reminder_time: Some(NOW - 40 * 60_000),
            continuous_active_ms: 65 * 60_000,
            recent_interactions: vec![NOW - DENSITY_WINDOW_MS - 1],
            ..SessionState::default()
        });
        manager.set_intensity(100);
        let mut state = manager.state.lock().unwrap();
        assert!(evaluate_fatigue_reminder(&state, NOW, 14).is_none());
        let session = state.current_session.as_mut().unwrap();
        session.recent_interactions.push(NOW - 1);
        session.continuous_active_ms = 10 * 60_000;
        assert!(evaluate_fatigue_reminder(&state, NOW, 14).is_none());
    }

    #[test]
    fn cumulative_curve_boundaries_are_unchanged() {
        const NOW: i64 = 1_700_000_000_000;
        let manager = manager_with_session(SessionState::default());
        manager.state.lock().unwrap().today.date = Local
            .timestamp_millis_opt(NOW)
            .single()
            .unwrap()
            .format("%Y-%m-%d")
            .to_string();
        for (minutes, expected) in [
            (209_u64, 0.0),
            (210, 0.0),
            (360, 20.0),
            (480, 35.0),
            (600, 50.0),
            (900, 50.0),
        ] {
            manager.state.lock().unwrap().today.active_ms = minutes * 60 * 1000;
            let breakdown = compute_fatigue_at(&manager, NOW, 12);
            assert!(
                (breakdown.cumulative - expected).abs() < 1e-9,
                "unexpected cumulative score at {minutes} minutes"
            );
        }
    }

    #[test]
    fn time_of_day_boundaries_are_unchanged() {
        let manager = manager_with_session(session_with_continuous_ms(90 * 60 * 1000));
        for (hour, multiplier, late) in [
            (4, 1.5, true),
            (5, 1.0, false),
            (8, 1.0, false),
            (9, 0.8, false),
            (11, 0.8, false),
            (12, 1.0, false),
            (19, 1.0, false),
            (20, 1.2, false),
            (21, 1.2, false),
            (22, 1.5, true),
        ] {
            let breakdown = compute_fatigue_at(&manager, 0, hour);
            // At 90 active minutes: session=30 and the preserved no-prior-
            // summary break behavior contributes -5.
            assert!((breakdown.total - 25.0 * multiplier).abs() < 1e-9);
            assert_eq!(breakdown.late_night, late);
        }
    }

    #[test]
    fn break_debt_boundaries_are_unchanged() {
        let mut session = SessionState {
            last_break_duration_ms: Some(5 * 60 * 1000 - 1),
            ..SessionState::default()
        };
        assert_eq!(compute_break_debt(&session, 59 * 60 * 1000), 0.0);

        session.last_break_duration_ms = Some(5 * 60 * 1000);
        assert_eq!(compute_break_debt(&session, 59 * 60 * 1000), -5.0);
        session.last_break_duration_ms = Some(15 * 60 * 1000 - 1);
        assert_eq!(compute_break_debt(&session, 59 * 60 * 1000), -5.0);
        session.last_break_duration_ms = Some(15 * 60 * 1000);
        assert_eq!(compute_break_debt(&session, 59 * 60 * 1000), -15.0);

        assert_eq!(compute_break_debt(&session, 60 * 60 * 1000), -5.0);
        assert_eq!(compute_break_debt(&session, 120 * 60 * 1000), 0.0);

        session.last_break_duration_ms = Some(5 * 60 * 1000 - 1);
        assert_eq!(compute_break_debt(&session, 180 * 60 * 1000), 0.0);
        assert_eq!(compute_break_debt(&session, 180 * 60 * 1000 + 1), 20.0);
    }

    #[test]
    fn long_work_restores_break_debt_and_respects_the_minimum_gap() {
        const NOW: i64 = 1_750_000_000_000;
        for previous_break in [None, Some(15 * 60_000)] {
            let manager = manager_with_session(SessionState {
                last_break_duration_ms: previous_break,
                continuous_active_ms: 181 * 60_000,
                last_reminder_time: Some(NOW - 30 * 60_000),
                reminder_cooldown_until: Some(NOW - 2 * 60_000),
                ..SessionState::default()
            });
            manager.set_intensity(100);
            assert!(check_fatigue_at(&manager, NOW - 1, 14).is_none());
            assert_eq!(
                check_fatigue_at(&manager, NOW, 14).unwrap().reason,
                FatigueReason::NoBreaks
            );
            assert_eq!(
                check_fatigue_at(&manager, NOW, 23).unwrap().reason,
                FatigueReason::LateNight
            );
        }
    }

    #[test]
    fn truncated_submission_history_never_invents_acceleration() {
        const NOW: i64 = 1_750_000_000_000;
        let manager = manager_with_session(SessionState::default());
        for n in 0..90 {
            let t = NOW - 2 * DENSITY_WINDOW_MS + n * DENSITY_WINDOW_MS / 45;
            let source = format!("project-{}", n % 3);
            let turn = n.to_string();
            manager.record_event_at(
                ActivityEventKind::UserPromptSubmit,
                Some(&source),
                Some(&turn),
                t,
            );
            manager.record_event_at(ActivityEventKind::Stop, Some(&source), Some(&turn), t + 1);
        }
        assert_eq!(compute_fatigue_at(&manager, NOW, 14).density, 0.0);
    }

    #[test]
    fn density_windows_and_ratio_boundaries_are_unchanged() {
        const NOW: i64 = 2_000_000;
        const WINDOW: i64 = 10 * 60 * 1000;
        let timestamps = |recent: usize, previous: usize| {
            std::iter::repeat_n(NOW - 1, recent)
                .chain(std::iter::repeat_n(NOW - WINDOW, previous))
                .collect::<Vec<_>>()
        };

        assert_eq!(compute_density_acceleration(&timestamps(12, 1), NOW), 0.0);
        assert_eq!(compute_density_acceleration(&timestamps(13, 1), NOW), 10.0);
        assert_eq!(compute_density_acceleration(&timestamps(5, 2), NOW), 8.0);
        assert_eq!(compute_density_acceleration(&timestamps(6, 2), NOW), 15.0);
        assert_eq!(compute_density_acceleration(&timestamps(9, 5), NOW), 0.0);
        assert_eq!(compute_density_acceleration(&timestamps(10, 5), NOW), 8.0);
        assert_eq!(compute_density_acceleration(&timestamps(2, 4), NOW), 0.0);
        assert_eq!(compute_density_acceleration(&timestamps(1, 4), NOW), -5.0);

        let exact_edges = vec![NOW, NOW - WINDOW, NOW - 2 * WINDOW];
        // [0, 10m) and [10m, 20m): the exact 20m point is excluded.
        assert_eq!(compute_density_acceleration(&exact_edges, NOW), 0.0);
    }

    #[test]
    fn concurrent_claims_reserve_at_most_one_reminder() {
        const NOW: i64 = 20_000_000;
        let manager = Arc::new(manager_with_session(session_with_continuous_ms(
            45 * 60 * 1000,
        )));
        let barrier = Arc::new(Barrier::new(32));
        let mut threads = Vec::new();
        for _ in 0..32 {
            let manager = Arc::clone(&manager);
            let barrier = Arc::clone(&barrier);
            threads.push(std::thread::spawn(move || {
                barrier.wait();
                claim_fatigue_reminder_at(&manager, NOW, 12, manager.monitoring_generation())
                    .is_some()
            }));
        }
        let claims = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .filter(|claimed| *claimed)
            .count();
        assert_eq!(claims, 1);

        let state = manager.state.lock().unwrap();
        let session = state.current_session.as_ref().unwrap();
        assert_eq!(session.last_reminder_time, Some(NOW));
        let deadline = session.reminder_cooldown_until.unwrap();
        let base = base_cooldown_ms(state.intensity) as f64;
        assert!(deadline >= NOW + (base * 0.85) as i64);
        assert!(deadline <= NOW + (base * 1.15) as i64);
    }

    #[test]
    fn completed_pause_or_disconnect_blocks_a_previously_eligible_stop_claim() {
        const NOW: i64 = 20_000_000;

        for disconnected in [false, true] {
            let manager = manager_with_session(SessionState {
                start_time: NOW - 45 * 60_000,
                active_ms: 45 * 60_000,
                continuous_active_ms: 45 * 60_000,
                in_flight: vec![crate::state::InFlightTurn {
                    source_id: Some("source-a".into()),
                    turn_id: Some("turn-a".into()),
                    started_at: NOW - 1,
                    ..crate::state::InFlightTurn::default()
                }],
                ..SessionState::default()
            });
            let stop = manager.record_event_at(
                ActivityEventKind::Stop,
                Some("source-a"),
                Some("turn-a"),
                NOW,
            );
            assert!(stop.should_check_fatigue);

            // This is the exact problematic interleaving: Stop records first,
            // then Pause/Disconnect completes before the notification claim.
            {
                let mut state = manager.state.lock().unwrap();
                state.monitoring_enabled = false;
                state.claude_disconnected = disconnected;
            }
            assert!(
                claim_fatigue_reminder_at(&manager, NOW, 12, manager.monitoring_generation())
                    .is_none()
            );
            let state = manager.state.lock().unwrap();
            let session = state.current_session.as_ref().unwrap();
            assert_eq!(session.last_reminder_time, None);
            assert_eq!(session.reminder_cooldown_until, None);
        }
    }

    #[test]
    fn a_pre_pause_event_cannot_reserve_a_reminder_after_resume() {
        const NOW: i64 = 20_000_000;
        let manager = manager_with_session(SessionState {
            start_time: NOW - 45 * 60_000,
            active_ms: 45 * 60_000,
            continuous_active_ms: 45 * 60_000,
            ..SessionState::default()
        });
        let generation = manager.monitoring_generation();
        // A protected save still pauses this run and invalidates queued work.
        manager.set_monitoring_enabled_and_save(false).unwrap();
        manager.state.lock().unwrap().monitoring_enabled = true;
        assert!(claim_fatigue_reminder_at(&manager, NOW, 12, generation).is_none());
        let state = manager.state.lock().unwrap();
        let session = state.current_session.as_ref().unwrap();
        assert_eq!(session.last_reminder_time, None);
        assert_eq!(session.reminder_cooldown_until, None);
    }

    #[test]
    fn dominant_reason_favors_late_night() {
        let b = FatigueBreakdown {
            session: 100.0,
            cumulative: 100.0,
            density: 100.0,
            break_debt: 100.0,
            late_night: true,
            total: 50.0,
        };
        assert_eq!(b.dominant_reason(), FatigueReason::LateNight);
    }

    #[test]
    fn dominant_reason_picks_highest_contributor() {
        let b = FatigueBreakdown {
            session: 10.0,
            cumulative: 5.0,
            density: 50.0,
            break_debt: 2.0,
            late_night: false,
            total: 67.0,
        };
        assert_eq!(b.dominant_reason(), FatigueReason::RapidPrompting);

        let b = FatigueBreakdown {
            session: 40.0,
            cumulative: 10.0,
            density: 5.0,
            break_debt: 2.0,
            late_night: false,
            total: 57.0,
        };
        assert_eq!(b.dominant_reason(), FatigueReason::LongSession);
    }

    #[test]
    fn natural_pause_requires_minimum_history() {
        // Too few samples: defaults to "in pause".
        assert!(is_natural_pause(&[], 1000));
        assert!(is_natural_pause(&[100], 1000));
        assert!(is_natural_pause(&[100, 200], 1000));
    }

    #[test]
    fn natural_pause_detects_gap_after_rapid_prompts() {
        // Tight cluster: gaps are 1s each.
        let base = 1_000_000;
        let interactions = vec![base, base + 1000, base + 2000, base + 3000];
        // Now = 5 seconds after last: gap = 2000 > median (1000) * 1.5.
        assert!(is_natural_pause(&interactions, base + 5000));
        // Now = 500ms after last: gap = 500 < median (1000) * 1.5.
        assert!(!is_natural_pause(&interactions, base + 3500));
    }

    #[test]
    fn fatigue_zero_without_session() {
        use std::path::PathBuf;
        let dir: PathBuf = std::env::temp_dir().join(format!(
            "breather-rules-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mgr = StateManager::with_data_dir(dir);
        let b = compute_fatigue(&mgr);
        assert_eq!(b.total, 0.0);
        assert!(check_fatigue(&mgr).is_none());
    }

    #[test]
    fn character_idle_without_session() {
        use std::path::PathBuf;
        let dir: PathBuf = std::env::temp_dir().join(format!(
            "breather-char1-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mgr = StateManager::with_data_dir(dir);
        assert_eq!(character_state(&mgr), "idle");
    }

    #[test]
    fn character_fresh_on_new_session() {
        use std::path::PathBuf;
        let dir: PathBuf = std::env::temp_dir().join(format!(
            "breather-char2-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mgr = StateManager::with_data_dir(dir);
        mgr.record_interaction();
        // A brand-new session has near-zero fatigue; should be fresh.
        assert_eq!(character_state(&mgr), "fresh");
    }

    #[test]
    fn check_fatigue_respects_cooldown() {
        use std::path::PathBuf;
        let dir: PathBuf = std::env::temp_dir().join(format!(
            "breather-cooldown-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mgr = StateManager::with_data_dir(dir);
        mgr.record_interaction();
        // Mark as just reminded. Cooldown should suppress the next check.
        mark_reminded(&mgr);
        assert!(
            check_fatigue(&mgr).is_none(),
            "should not fire while in cooldown"
        );
    }
}
