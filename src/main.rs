//! keyboard-debouncer — system-level key chatter filter for Linux (evdev/uinput)
//!
//! Grabs a physical keyboard device exclusively, debounces a target key,
//! then re-injects clean events via a virtual uinput device.
//!
//! Architecture:
//!   Physical keyboard → /dev/input/eventX  (grabbed exclusively)
//!       ↓  [this daemon]
//!   Virtual keyboard  → /dev/input/eventY  (seen by X11/Wayland/apps)
mod cli;
mod config;
mod debounce;
mod device;
mod tracker;
mod watch;

use chrono::{Local, Timelike};
use cli::CliAction;
use debounce::run_filter_loop;
use std::time::Duration;

// ── entry point ───────────────────────────────────────────────────────────────

fn main() {
    if let Err(e) = run() {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    match cli::parse_cli_args(std::env::args().skip(1))? {
        CliAction::Help => {
            cli::print_help();
            Ok(())
        }
        CliAction::Version => {
            println!("keyboard-debouncer {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        CliAction::Watch { log_forward } => watch::run_client(log_forward),
        CliAction::Run {
            config_path,
            log_forward,
        } => run_daemon(config::load(config_path, log_forward)?),
    }
}

/// Filter the configured keyboard until a fatal error, reconnecting when it is unplugged.
fn run_daemon(mut cfg: config::Config) -> Result<(), Box<dyn std::error::Error>> {
    println!("keyboard-debouncer {} starting", env!("CARGO_PKG_VERSION"));
    println!("  target keys: {:?}", cfg.keys);
    println!("  debounce all: {}", cfg.debounce.debounce_all);
    println!("  threshold : {} ms", cfg.debounce.threshold_ms);
    println!("  ext thres : {} ms", cfg.debounce.extended_threshold_ms);
    println!("  short hold: {} ms", cfg.debounce.short_hold_threshold_ms);
    println!("  log fwd   : {}", cfg.debounce.log_forward);
    if let Some(db) = &cfg.track_db {
        println!("  tracker   : {}", db.display());
        println!(
            "  keyboard ID: {}",
            cfg.keyboard_id.as_deref().unwrap_or("(missing)")
        );
    } else {
        println!("  tracker   : (disabled)");
    }
    println!();

    let tracker = tracker::Tracker::new(
        cfg.track_db.clone(),
        cfg.keyboard_id.as_deref(),
        &cfg.debounce,
        &cfg.keys,
    )?;
    let mut live_stream = watch::LiveStream::bind();
    let mut connected_before = false;
    let mut last_message_was_not_found = false;

    loop {
        // Re-resolve device path from name on each attempt (handles USB re-enumeration)
        if let Some(name) = &cfg.keyboard_name {
            match device::find_device_by_name(name) {
                Ok(path) => {
                    cfg.device_path = path;
                    connected_before = true;
                    last_message_was_not_found = false;
                }
                Err(_) => {
                    if !connected_before && !last_message_was_not_found {
                        eprintln!("⚠ Device not found. Waiting for connection…");
                        last_message_was_not_found = true;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
            }
        }

        match setup_and_filter(&cfg, &tracker, &mut live_stream) {
            Ok(()) => {
                eprintln!("⚠ Device disconnected. Waiting for reconnection…");
                std::thread::sleep(Duration::from_secs(1));
            }
            Err(e) => {
                eprintln!("Fatal error: {e}");
                return Err(e);
            }
        }
    }
}

/// Setup the device and run the debounce filter loop until the device is disconnected.
///
/// Returns `Ok(())` if the device was unplugged (allowing reconnection retry).
/// Returns `Err(_)` for fatal errors.
fn setup_and_filter(
    cfg: &config::Config,
    tracker: &tracker::Tracker,
    live_stream: &mut watch::LiveStream,
) -> Result<(), Box<dyn std::error::Error>> {
    let (mut real, mut virt) = device::acquire(&cfg.device_path)?;
    println!("Running… (Ctrl-C to stop)\n");

    // Hand off to the debounce filter loop. If the device is unplugged,
    // this will return Err(ENODEV) which we convert to Ok() to trigger reconnection.
    match run_filter_loop(
        &mut real,
        &mut virt,
        &cfg.keys,
        &cfg.debounce,
        tracker,
        live_stream,
        cfg.debounce.debounce_all,
    ) {
        Err(e) if device::is_device_disconnected(e.as_ref()) => Ok(()),
        other => other,
    }
}

// ── helpers ───────────────────────────────────────────────────────────────────

/// Returns a local wall-clock timestamp string: `HH:MM:SS.mmm`
pub fn fmt_ts_from(now: std::time::SystemTime) -> String {
    let now: chrono::DateTime<Local> = now.into();
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        now.hour(),
        now.minute(),
        now.second(),
        now.timestamp_subsec_millis()
    )
}
