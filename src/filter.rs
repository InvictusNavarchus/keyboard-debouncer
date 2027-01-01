//! Event loop: reads the keyboard, applies debounce decisions, and sends the
//! results to the virtual device, the log, and the tracker.

use crate::config::DebounceConfig;
use crate::debounce::{EventDecision, PerKeyState, Thresholds};
use crate::tracker::Tracker;
use crate::watch::{LiveStream, LogLine};
use chrono::{Local, Timelike};
use evdev::{uinput::VirtualDevice, Device, EventSummary, KeyCode};
use std::{
    collections::{HashMap, HashSet},
    time::{Instant, SystemTime},
};

// ── modifier key detection ────────────────────────────────────────────────────

/// Keys that should never be debounced in `debounce_all` mode.
/// Modifiers, locks, and media controls don't chatter and have
/// different timing semantics (held-down combos, etc.).
fn is_modifier_key(key: KeyCode) -> bool {
    matches!(
        key,
        KeyCode::KEY_LEFTSHIFT
            | KeyCode::KEY_RIGHTSHIFT
            | KeyCode::KEY_LEFTCTRL
            | KeyCode::KEY_RIGHTCTRL
            | KeyCode::KEY_LEFTALT
            | KeyCode::KEY_RIGHTALT
            | KeyCode::KEY_LEFTMETA
            | KeyCode::KEY_RIGHTMETA
            | KeyCode::KEY_CAPSLOCK
            | KeyCode::KEY_NUMLOCK
            | KeyCode::KEY_SCROLLLOCK
            | KeyCode::KEY_FN
    )
}

// ── filter loop ───────────────────────────────────────────────────────────────

/// A key's debounce state and the log lines waiting for context.
struct TrackedKey {
    state: PerKeyState,
    /// Buffered forward log messages, emitted only when a subsequent suppress
    /// provides context.
    pending: Vec<LogLine>,
}

/// Core event loop.
///
/// Timing is tracked for every key; only debounce targets are filtered. Each key
/// has its own independent state.
pub fn run_filter_loop(
    real: &mut Device,
    virt: &mut VirtualDevice,
    keys: &[KeyCode],
    cfg: &DebounceConfig,
    tracker: &Tracker,
    live_stream: &mut LiveStream,
    debounce_all: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let thresholds = Thresholds::from(cfg);
    let target_keys: HashSet<KeyCode> = keys.iter().copied().collect();
    let mut tracked_keys: HashMap<KeyCode, TrackedKey> = HashMap::new();

    loop {
        for event in real.fetch_events()? {
            // Only key events need timing and debounce state.
            let target_key = match event.destructure() {
                EventSummary::Key(_, k, _) => k,
                _ => {
                    virt.emit(&[event])?;
                    continue;
                }
            };

            // Capture each clock once, before decisions, formatting, and logging.
            let now = Instant::now();
            let wall_time = SystemTime::now();
            let is_target =
                target_keys.contains(&target_key) || (debounce_all && !is_modifier_key(target_key));
            // Keep timing state for non-target keys too; they are still tracked.
            let TrackedKey { state, pending } =
                tracked_keys
                    .entry(target_key)
                    .or_insert_with(|| TrackedKey {
                        state: PerKeyState::new(),
                        pending: Vec::new(),
                    });
            let timing = state.timing(event.value(), now);

            if !is_target {
                state.record_unfiltered(event.value(), now);
                tracker.track(target_key, event.value(), false, wall_time, timing);
                virt.emit(&[event])?;
                continue;
            }

            let decision = state.process(target_key, event.value(), now, timing, &thresholds);
            let forward = matches!(decision, EventDecision::Forward { .. });
            log_decision(
                &decision,
                event.value(),
                &fmt_ts_from(wall_time),
                cfg.log_forward,
                pending,
                live_stream,
            );

            tracker.track(target_key, event.value(), !forward, wall_time, timing);

            if forward {
                virt.emit(&[event])?;
            }
        }
    }
}

/// Log a decision to stderr and attached watchers.
///
/// Forwarded events are normally held in `pending` and shown only if a later
/// suppression needs them as context. `log_forward` shows them immediately.
fn log_decision(
    decision: &EventDecision,
    value: i32,
    ts: &str,
    log_forward: bool,
    pending: &mut Vec<LogLine>,
    live_stream: &mut LiveStream,
) {
    let is_down = value == 1;
    match decision {
        EventDecision::Forward { reason } => {
            let line = LogLine::forward(ts, is_down, reason);

            // A new press starts a new context. Clear before buffering its own
            // line, which must survive for the UP and any following suppress.
            if is_down {
                pending.clear();
            }

            if log_forward {
                live_stream.emit_stderr(&line);
                live_stream.broadcast(&line, None);
            } else {
                live_stream.broadcast(&line, Some(true));
                pending.push(line);
            }
        }

        EventDecision::Suppress { reason } => {
            // --log-forward watchers already received these lines.
            for line in pending.drain(..) {
                live_stream.emit_stderr(&line);
                live_stream.broadcast(&line, Some(false));
            }
            let line = LogLine::suppress(ts, is_down, reason);
            live_stream.emit_stderr(&line);
            live_stream.broadcast(&line, None);
        }
    }
}

/// Returns a local wall-clock timestamp string: `HH:MM:SS.mmm`
fn fmt_ts_from(now: SystemTime) -> String {
    let now: chrono::DateTime<Local> = now.into();
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        now.hour(),
        now.minute(),
        now.second(),
        now.timestamp_subsec_millis()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_decision_flushes_pending_context_only_to_default_watchers() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixStream;
        use std::time::{Duration, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sock_path = std::env::temp_dir().join(format!(
            "kbd-debouncer-debounce-watch-{}-{nanos}.sock",
            std::process::id()
        ));
        let mut live_stream = LiveStream::bind_at(&sock_path).unwrap();

        let mut c_default = UnixStream::connect(&sock_path).unwrap();
        c_default.set_nonblocking(true).unwrap();
        c_default.write_all(&[0]).unwrap();

        let mut c_forward = UnixStream::connect(&sock_path).unwrap();
        c_forward.set_nonblocking(true).unwrap();
        c_forward.write_all(&[0x01]).unwrap(); // FLAG_LOG_FORWARD, plain text

        let base = Instant::now();
        let mut state = PerKeyState::new();
        let mut pending = Vec::new();
        let thresholds = Thresholds::from(&DebounceConfig {
            threshold_ms: 30,
            extended_threshold_ms: 100,
            short_hold_threshold_ms: 70,
            micro_hold_threshold_ms: 20,
            micro_extended_threshold_ms: 150,
            log_forward: false,
            debounce_all: false,
        });

        for (value, offset_ms) in [(1, 0), (0, 80), (1, 90)] {
            let now = base + Duration::from_millis(offset_ms);
            let timing = state.timing(value, now);
            let decision = state.process(KeyCode::KEY_K, value, now, timing, &thresholds);
            log_decision(
                &decision,
                value,
                "12:00:00.000",
                false,
                &mut pending,
                &mut live_stream,
            );
        }

        let mut buf_def = String::new();
        let _ = c_default.read_to_string(&mut buf_def);
        let mut buf_fwd = String::new();
        let _ = c_forward.read_to_string(&mut buf_fwd);

        // Both watchers see the exact same 3 lines (↓ FORWARD, ↑ FORWARD, ↓ SUPPRESS)
        // with zero duplicate FORWARD lines on the --log-forward watcher.
        assert_eq!(buf_def.lines().count(), 3, "{buf_def}");
        assert_eq!(buf_def, buf_fwd);

        let _ = std::fs::remove_file(&sock_path);
    }
}
