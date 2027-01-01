use crate::debounce::{
    DEFAULT_EXTENDED_THRESHOLD_MS, DEFAULT_MICRO_EXTENDED_THRESHOLD_MS,
    DEFAULT_MICRO_HOLD_THRESHOLD_MS, DEFAULT_SHORT_HOLD_THRESHOLD_MS, DEFAULT_THRESHOLD_MS,
};
use evdev::KeyCode;
use std::collections::HashMap;
use std::path::PathBuf;

/// Configuration for debounce filtering.
pub struct DebounceConfig {
    pub threshold_ms: u64,
    pub extended_threshold_ms: u64,
    pub short_hold_threshold_ms: u64,
    pub micro_hold_threshold_ms: u64,
    pub micro_extended_threshold_ms: u64,
    pub log_forward: bool,
    pub debounce_all: bool,
}

/// Top-level application configuration.
pub struct Config {
    pub device_path: PathBuf,
    pub keyboard_name: Option<String>, // Stored for re-resolution on USB re-enumeration
    pub keys: Vec<KeyCode>,
    pub debounce: DebounceConfig,
    pub track_db: Option<PathBuf>,
    pub keyboard_id: Option<String>,
}

fn load_conf(path: &std::path::Path) -> HashMap<String, String> {
    let content = std::fs::read_to_string(path).unwrap_or_default();
    content
        .lines()
        .filter(|l| !l.trim_start().starts_with('#') && l.contains('='))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

fn resolve_config_path(
    explicit_path: Option<PathBuf>,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if let Some(path) = explicit_path {
        Ok(path)
    } else {
        let local = PathBuf::from("debouncer.conf");
        let etc = PathBuf::from("/etc/debouncer.conf");
        if local.exists() {
            Ok(local)
        } else if etc.exists() {
            Ok(etc)
        } else {
            Err(
                "Could not find debouncer.conf in current directory or /etc/. Please create one."
                    .into(),
            )
        }
    }
}

/// Load settings from `explicit_path`, or from the default locations when it is `None`.
///
/// `log_forward` is the command-line flag; it can enable the setting but not disable it.
pub fn load(
    explicit_path: Option<PathBuf>,
    log_forward: bool,
) -> Result<Config, Box<dyn std::error::Error>> {
    let conf_path = resolve_config_path(explicit_path)?;
    let conf = load_conf(&conf_path);

    let keys_raw = conf
        .get("KEYS")
        .ok_or(format!("KEYS is required in {}", conf_path.display()))?;
    let mut target_keys: Vec<KeyCode> = Vec::new();
    for name in keys_raw.split(',') {
        let name = name.trim();
        target_keys.push(name.parse::<KeyCode>().map_err(|_| {
            format!("Unknown key name: '{name}'. Use evtest format, e.g. KEY_K, KEY_ENTER")
        })?);
    }
    if target_keys.is_empty() {
        return Err("KEYS value must not be empty".into());
    }

    let threshold_ms = conf
        .get("THRESHOLD_MS")
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_THRESHOLD_MS);

    let extended_threshold_ms = conf
        .get("EXTENDED_THRESHOLD_MS")
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_EXTENDED_THRESHOLD_MS);

    let short_hold_threshold_ms = conf
        .get("SHORT_HOLD_THRESHOLD_MS")
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_SHORT_HOLD_THRESHOLD_MS);

    let micro_hold_threshold_ms = conf
        .get("MICRO_HOLD_THRESHOLD_MS")
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_MICRO_HOLD_THRESHOLD_MS);

    let micro_extended_threshold_ms = conf
        .get("MICRO_EXTENDED_THRESHOLD_MS")
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_MICRO_EXTENDED_THRESHOLD_MS);

    let log_forward = log_forward
        || conf
            .get("LOG_FORWARD")
            .map(|v| v == "true")
            .unwrap_or(false);

    let debounce_all = conf
        .get("DEBOUNCE_ALL_KEYS")
        .map(|v| v == "true")
        .unwrap_or(false);

    let keyboard_name = conf.get("KEYBOARD_NAME").cloned();
    let device_path = if let Some(path_str) = conf.get("DEVICE_PATH") {
        let path = PathBuf::from(path_str);
        // Only validate explicit DEVICE_PATH exists; KEYBOARD_NAME resolution happens in main loop
        if !path.exists() {
            return Err(format!("Device path {} does not exist", path.display()).into());
        }
        path
    } else if keyboard_name.is_some() {
        // Device will be discovered in the main loop; use placeholder for now
        PathBuf::from("")
    } else {
        return Err("Either DEVICE_PATH or KEYBOARD_NAME must be set in config".into());
    };

    let track_db = conf.get("TRACK_DB").map(PathBuf::from);
    let keyboard_id = parse_keyboard_id(&conf, track_db.is_some())?;

    Ok(Config {
        device_path,
        keyboard_name,
        keys: target_keys,
        debounce: DebounceConfig {
            threshold_ms,
            extended_threshold_ms,
            short_hold_threshold_ms,
            micro_hold_threshold_ms,
            micro_extended_threshold_ms,
            log_forward,
            debounce_all,
        },
        track_db,
        keyboard_id,
    })
}

fn parse_keyboard_id(
    conf: &HashMap<String, String>,
    tracking: bool,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let identity = conf
        .get("KEYBOARD_ID")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    if tracking && identity.is_none() {
        return Err("KEYBOARD_ID is required when TRACK_DB is enabled; choose a unique label for this physical keyboard".into());
    }
    Ok(identity.map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_identity_is_required_only_for_tracking() {
        let mut conf = HashMap::new();
        assert!(parse_keyboard_id(&conf, true).is_err());
        assert_eq!(parse_keyboard_id(&conf, false).unwrap(), None);
        for blank in ["", "   "] {
            conf.insert("KEYBOARD_ID".into(), blank.into());
            assert!(parse_keyboard_id(&conf, true).is_err());
        }
        conf.insert("KEYBOARD_ID".into(), " desk-01 ".into());
        assert_eq!(
            parse_keyboard_id(&conf, true).unwrap().as_deref(),
            Some("desk-01")
        );
    }
}
