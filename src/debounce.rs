//! Debounce decisions and the per-key state behind them. Performs no I/O.

use crate::config::DebounceConfig;
use evdev::KeyCode;
use std::time::{Duration, Instant};

// ── thresholds ───────────────────────────────────────────────────────────────

/// The configured durations that drive debounce decisions.
pub struct Thresholds {
    normal: Duration,
    extended: Duration,
    micro_extended: Duration,
    short_hold: Duration,
    micro_hold: Duration,
}

impl From<&DebounceConfig> for Thresholds {
    fn from(cfg: &DebounceConfig) -> Self {
        Self {
            normal: Duration::from_millis(cfg.threshold_ms),
            extended: Duration::from_millis(cfg.extended_threshold_ms),
            micro_extended: Duration::from_millis(cfg.micro_extended_threshold_ms),
            short_hold: Duration::from_millis(cfg.short_hold_threshold_ms),
            micro_hold: Duration::from_millis(cfg.micro_hold_threshold_ms),
        }
    }
}

// ── hold tier ────────────────────────────────────────────────────────────────

/// Classifies the duration of the last forwarded keypress to select how
/// aggressive the next debounce window should be.
///
/// - [`Micro`]: hold < `MICRO_HOLD_THRESHOLD_MS` — hardware ghost contact,
///   arms the maximum lockout window.
/// - [`Short`]: hold in `[MICRO_HOLD, SHORT_HOLD)` — suspicious partial contact,
///   arms the extended lockout window.
/// - [`Normal`]: hold ≥ `SHORT_HOLD_THRESHOLD_MS` — legitimate press, uses
///   the base threshold.
#[derive(Default)]
enum HoldTier {
    #[default]
    Normal,
    Short,
    Micro,
}

impl HoldTier {
    /// An unknown hold counts as normal: without a measured press there is no
    /// evidence of chatter.
    fn classify(hold: Option<Duration>, thresholds: &Thresholds) -> Self {
        match hold {
            Some(h) if h < thresholds.micro_hold => Self::Micro,
            Some(h) if h < thresholds.short_hold => Self::Short,
            _ => Self::Normal,
        }
    }
}

// ── event timing ──────────────────────────────────────────────────────────────

/// Durations measured once from the event's monotonic capture.
#[derive(Clone, Copy, Debug, Default)]
pub struct EventTiming {
    pub gap: Option<Duration>,
    pub hold: Option<Duration>,
}

// ── per-key debounce state ────────────────────────────────────────────────────

/// Whether to forward or suppress an event, with the reason to log.
pub enum EventDecision {
    Forward { reason: String },
    Suppress { reason: String },
}

/// Independent timing state for each key, with suppression/tier state used only
/// for debounce targets. Instances live in the filter loop's key map.
pub struct PerKeyState {
    /// Instant of the last UP event (forwarded OR suppressed) for gap measurement.
    /// Updated on every UP — forwarded and suppressed — because physically the key
    /// released at that moment regardless of our forwarding decision.
    last_up: Option<Instant>,
    /// Instant of the last DN, forwarded or suppressed (to measure hold duration).
    last_dn_at: Option<Instant>,
    /// true while we are inside a suppressed press/release pair (so we can
    /// also swallow the matching UP).
    suppressed: bool,
    /// How the previous forwarded hold was classified. Determines which
    /// debounce threshold applies to the next DN event.
    last_hold_tier: HoldTier,
}

impl PerKeyState {
    pub fn timing(&self, value: i32, now: Instant) -> EventTiming {
        EventTiming {
            gap: if value == 1 {
                self.last_up.map(|up| now.duration_since(up))
            } else {
                None
            },
            hold: if value == 0 {
                self.last_dn_at.map(|down| now.duration_since(down))
            } else {
                None
            },
        }
    }

    pub fn new() -> Self {
        Self {
            last_up: None,
            last_dn_at: None,
            suppressed: false,
            last_hold_tier: HoldTier::Normal,
        }
    }

    /// Record the capture of a key that is tracked but never filtered.
    pub fn record_unfiltered(&mut self, value: i32, now: Instant) {
        match value {
            1 => self.last_dn_at = Some(now),
            0 => self.last_up = Some(now),
            _ => {}
        }
    }

    /// Select the active threshold based on the previous hold's tier, returning
    /// both the duration and a label for logging.
    fn active_threshold(&self, thresholds: &Thresholds) -> (Duration, &'static str) {
        match self.last_hold_tier {
            HoldTier::Micro => (thresholds.micro_extended, "micro-extended"),
            HoldTier::Short => (thresholds.extended, "extended"),
            HoldTier::Normal => (thresholds.normal, "normal"),
        }
    }

    /// Decide whether to forward or suppress an event, and update the state to match.
    ///
    /// `timing` must come from [`Self::timing`] for the same event, taken before
    /// this call. Performs no I/O, so the caller logs the returned reason.
    ///
    /// Key down (value == 1):
    ///   • With no previous UP, forward it.
    ///   • If the gap since the last UP is at least the active threshold, it is a
    ///     legitimate press: forward it. The previous forwarded hold's tier
    ///     selects that threshold.
    ///   • Otherwise it is a bounce: suppress this DN *and* its UP.
    ///
    /// Key up (value == 0):
    ///   • If the matching DN was suppressed, suppress this UP too (prevents a
    ///     stray "key release" with no matching "key press").
    ///   • Otherwise forward it and classify the hold for the next DN.
    ///
    /// Auto-repeat (value == 2): forward unconditionally.
    pub fn process(
        &mut self,
        key: KeyCode,
        value: i32,
        now: Instant,
        timing: EventTiming,
        thresholds: &Thresholds,
    ) -> EventDecision {
        match value {
            1 => self.process_down(key, now, timing.gap, thresholds),
            0 => self.process_up(key, now, timing.hold, thresholds),
            2 => EventDecision::Forward {
                reason: format!("{key:?}  (auto-repeat)"),
            },
            _ => EventDecision::Forward {
                reason: format!("{key:?}"),
            },
        }
    }

    fn process_down(
        &mut self,
        key: KeyCode,
        now: Instant,
        gap: Option<Duration>,
        thresholds: &Thresholds,
    ) -> EventDecision {
        self.last_dn_at = Some(now);

        let Some(gap) = gap else {
            // First press ever — no reference UP to compare against.
            self.suppressed = false;
            return EventDecision::Forward {
                reason: format!("{key:?}  (first press, no prior UP recorded)"),
            };
        };

        let (active_threshold, threshold_label) = self.active_threshold(thresholds);
        let active_threshold_ms = active_threshold.as_millis();
        let gap_ms = gap.as_micros() as f64 / 1000.0;
        self.suppressed = gap < active_threshold;

        if self.suppressed {
            EventDecision::Suppress {
                reason: format!(
                    "{key:?}  gap={gap_ms:.2}ms < {active_threshold_ms}ms ({threshold_label} threshold)  [chatter]"
                ),
            }
        } else {
            EventDecision::Forward {
                reason: format!(
                    "{key:?}  gap={gap_ms:.2}ms ≥ {active_threshold_ms}ms ({threshold_label} threshold)"
                ),
            }
        }
    }

    fn process_up(
        &mut self,
        key: KeyCode,
        now: Instant,
        hold: Option<Duration>,
        thresholds: &Thresholds,
    ) -> EventDecision {
        // Measure the next gap from this physical release even when it is
        // suppressed. Otherwise a bounce's UP would be invisible to gap
        // measurement, which could let a later press slip through despite being
        // within the threshold.
        self.last_up = Some(now);
        let hold_str = fmt_hold(hold);

        if self.suppressed {
            // Do NOT touch last_hold_tier here. It describes the last *forwarded*
            // hold, and a bounce's duration is noise that says nothing about
            // whether the switch has recovered. Resetting it would disarm the
            // longer threshold after a single bounce; only a new forwarded press
            // with a normal hold should do that.
            self.suppressed = false;
            return EventDecision::Suppress {
                reason: format!("{key:?}  hold={hold_str} (paired UP for suppressed DN)"),
            };
        }

        self.last_hold_tier = HoldTier::classify(hold, thresholds);
        let reason = match self.last_hold_tier {
            HoldTier::Micro => {
                let next_ms = thresholds.micro_extended.as_millis();
                format!("{key:?}  hold={hold_str}  ⚠ micro hold → next threshold={next_ms}ms (micro-extended)")
            }
            HoldTier::Short => {
                let next_ms = thresholds.extended.as_millis();
                format!("{key:?}  hold={hold_str}  ⚠ short hold → next threshold={next_ms}ms (extended)")
            }
            HoldTier::Normal => format!("{key:?}  hold={hold_str}"),
        };
        EventDecision::Forward { reason }
    }
}

// ── hold duration helper ──────────────────────────────────────────────────────

/// Format the already measured hold without reading the clock again.
fn fmt_hold(hold: Option<Duration>) -> String {
    hold.map(|h| format!("{:.2}ms", h.as_micros() as f64 / 1000.0))
        .unwrap_or_else(|| "?".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const THRESHOLDS: Thresholds = Thresholds {
        normal: Duration::from_millis(30),
        extended: Duration::from_millis(100),
        micro_extended: Duration::from_millis(150),
        short_hold: Duration::from_millis(70),
        micro_hold: Duration::from_millis(20),
    };

    fn step(state: &mut PerKeyState, value: i32, now: Instant) -> (bool, EventTiming, String) {
        let timing = state.timing(value, now);
        match state.process(KeyCode::KEY_A, value, now, timing, &THRESHOLDS) {
            EventDecision::Forward { reason } => (true, timing, reason),
            EventDecision::Suppress { reason } => (false, timing, reason),
        }
    }

    #[test]
    fn hold_log_and_tier_use_the_same_capture_at_boundaries() {
        let base = Instant::now();
        for (micros, expected_tier, label) in [
            (19_999, HoldTier::Micro, "micro hold"),
            (20_000, HoldTier::Short, "short hold"),
            (69_999, HoldTier::Short, "short hold"),
            (70_000, HoldTier::Normal, "hold=70.00ms"),
        ] {
            let mut state = PerKeyState::new();
            let (forward, timing, _) = step(&mut state, 1, base);
            assert!(forward);
            assert!(timing.gap.is_none());
            assert_eq!(state.last_dn_at, Some(base));
            let elapsed = Duration::from_micros(micros);
            let release = base + elapsed;
            let (forward, timing, reason) = step(&mut state, 0, release);
            assert!(forward);
            assert_eq!(timing.hold, Some(elapsed));
            assert_eq!(state.last_up, Some(release));
            assert_eq!(
                std::mem::discriminant(&state.last_hold_tier),
                std::mem::discriminant(&expected_tier)
            );
            assert!(reason.contains(label), "{reason}");
        }
    }

    #[test]
    fn gap_boundary_uses_the_captured_duration_for_every_tier() {
        let base = Instant::now();
        for (tier, threshold) in [
            (HoldTier::Normal, 30),
            (HoldTier::Short, 100),
            (HoldTier::Micro, 150),
        ] {
            let mut state = PerKeyState::new();
            state.last_hold_tier = tier;
            state.last_up = Some(base);
            let just_below = Duration::from_micros(threshold * 1000 - 1);
            let (forward, timing, _) = step(&mut state, 1, base + just_below);
            assert!(!forward);
            assert_eq!(timing.gap, Some(just_below));
            assert_eq!(state.last_dn_at, Some(base + just_below));
            // Reuse the same preceding UP to test exact equality independently.
            let exact = Duration::from_millis(threshold);
            let (forward, timing, _) = step(&mut state, 1, base + exact);
            assert!(forward);
            assert_eq!(timing.gap, Some(exact));
        }
    }

    #[test]
    fn suppressed_releases_update_gap_origin_without_disarming_the_hold_tier() {
        let base = Instant::now();
        let mut state = PerKeyState::new();
        step(&mut state, 1, base);
        step(&mut state, 0, base + Duration::from_millis(10));
        assert!(!step(&mut state, 1, base + Duration::from_millis(30)).0);
        let (forward, timing, _) = step(&mut state, 0, base + Duration::from_millis(35));
        assert!(!forward);
        assert_eq!(timing.hold, Some(Duration::from_millis(5)));
        assert!(matches!(state.last_hold_tier, HoldTier::Micro));
        let (forward, timing, _) = step(&mut state, 1, base + Duration::from_millis(184));
        assert!(!forward);
        assert_eq!(timing.gap, Some(Duration::from_millis(149)));
        step(&mut state, 0, base + Duration::from_millis(190));
        assert!(step(&mut state, 1, base + Duration::from_millis(340)).0);
    }

    #[test]
    fn repeats_have_no_durations_and_do_not_move_press_or_release_captures() {
        let base = Instant::now();
        let mut state = PerKeyState::new();
        step(&mut state, 1, base);
        let (forward, timing, _) = step(&mut state, 2, base + Duration::from_millis(50));
        assert!(forward);
        assert!(timing.gap.is_none() && timing.hold.is_none());
        assert_eq!(state.last_dn_at, Some(base));
        assert!(state.last_up.is_none());
        assert_eq!(
            step(&mut state, 0, base + Duration::from_millis(100))
                .1
                .hold,
            Some(Duration::from_millis(100))
        );
    }
}
