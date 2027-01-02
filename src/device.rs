//! Physical keyboard lifecycle: discovery, exclusive capture, and disconnect detection.

use evdev::{uinput::VirtualDevice, Device};
use std::error::Error as StdError;
use std::{
    io,
    os::unix::io::AsRawFd,
    path::{Path, PathBuf},
    time::Duration,
};

// ── discovery ─────────────────────────────────────────────────────────────────

pub fn find_device_by_name(target_name: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let mut permission_denied_count = 0usize;
    let mut found_any_event_node = false;

    match std::fs::read_dir("/dev/input") {
        Err(e) => {
            return Err(format!("Cannot read /dev/input: {e}").into());
        }
        Ok(entries) => {
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !fname.starts_with("event") {
                    continue;
                }
                found_any_event_node = true;

                match evdev::Device::open(&path) {
                    Ok(device) => {
                        if device.name().map(str::trim) == Some(target_name) {
                            return Ok(path);
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                        permission_denied_count += 1;
                    }
                    Err(_) => {}
                }
            }
        }
    }

    // Didn't find the device in this scan
    if permission_denied_count > 0 {
        Err(format!(
            "Device '{target_name}' not found — {permission_denied_count} input device(s) \
             unreadable due to permissions.\n\
             Fix: sudo usermod -aG input $USER  (then log out and back in)"
        )
        .into())
    } else if !found_any_event_node {
        Err(format!("Device '{target_name}' not found — no event nodes in /dev/input yet").into())
    } else {
        Err(format!("Device '{target_name}' not found in /dev/input").into())
    }
}

// ── acquisition ───────────────────────────────────────────────────────────────

/// Open the keyboard at `path`, mirror it as a virtual device, and grab it exclusively.
///
/// Blocks until every key is released.
pub fn acquire(path: &Path) -> Result<(Device, VirtualDevice), Box<dyn std::error::Error>> {
    let mut real = Device::open(path)?;

    println!("Device opened");
    println!("  name    : {}", real.name().unwrap_or("(unknown)"));
    println!("  path    : {}", path.display());

    let virt = build_virtual_device(&real)?;

    // CRITICAL: wait for all keys to be released BEFORE grabbing the device.
    //
    // If we grab first and then drain buffered UP events, X11/Wayland never
    // sees those UPs and believes the keys (e.g. Enter used to launch this
    // program) are still held — triggering endless auto-repeat on startup.
    //
    // By waiting here, the physical UP events flow through the normal kernel
    // → X11 path naturally, leaving X11's state clean before we take over.
    print!("Waiting for all keys to be released…");
    loop {
        let keys_held = real
            .get_key_state()
            .map(|ks| ks.iter().next().is_some())
            .unwrap_or(false);
        if !keys_held {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    println!(" done.");

    // Now safe to grab exclusively — X11 state is clean.
    real.grab()?;
    println!("Device grabbed.");

    // Brief sleep + drain to discard any events that sneaked into the kernel
    // buffer in the tiny window between the last key-state check and grab().
    std::thread::sleep(Duration::from_millis(50));
    while events_available(real.as_raw_fd()) {
        for _ in real.fetch_events()? {}
    }

    Ok((real, virt))
}

// ── device disconnection detection ─────────────────────────────────────────────

/// Check if an error is caused by device disconnection.
/// Returns true for:
/// - ENODEV (errno 19): device removed from running file descriptor
/// - ENOENT (errno 2): device node deleted, can't open on reconnection attempt
pub fn is_device_disconnected(err: &(dyn StdError + 'static)) -> bool {
    let mut current = Some(err);
    while let Some(err) = current {
        if let Some(io_err) = err.downcast_ref::<std::io::Error>() {
            match io_err.raw_os_error() {
                Some(19) => return true, // ENODEV — device removed from running handle
                Some(2) => return true,  // ENOENT — device node gone, can't open
                _ => {}
            }
        }
        current = err.source();
    }
    false
}

// ── startup drain helper ─────────────────────────────────────────────────────

/// Returns `true` if the device fd has events ready to read right now.
///
/// Uses `poll(timeout=0)` which returns immediately regardless of readiness —
/// it never blocks. This lets us call `fetch_events()` (which *does* block on
/// an empty buffer) only when we know data is waiting, avoiding a stall in the
/// startup drain loop.
fn events_available(fd: std::os::unix::io::RawFd) -> bool {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: pfd is a valid stack-allocated pollfd, count=1, timeout=0.
    let ret = unsafe { libc::poll(&mut pfd, 1, 0) };
    ret > 0 && (pfd.revents & libc::POLLIN) != 0
}

// ── virtual device construction ───────────────────────────────────────────────

/// Clone the capabilities of the real device into a new virtual uinput device.
/// We mirror keys, LEDs, and misc event types so the virtual keyboard is
/// indistinguishable from the physical one to applications.
fn build_virtual_device(real: &Device) -> Result<VirtualDevice, Box<dyn std::error::Error>> {
    let mut builder = VirtualDevice::builder()?.name("keyboard-debouncer");

    // Mirror supported keys (required; without this typing does nothing)
    if let Some(keys) = real.supported_keys() {
        builder = builder.with_keys(keys)?;
    }

    // Mirror misc events (some keyboards use them)
    if let Some(misc) = real.misc_properties() {
        builder = builder.with_msc(misc)?;
    }

    Ok(builder.build()?)
}
