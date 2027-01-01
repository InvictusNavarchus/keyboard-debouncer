//! Command-line arguments and help text.

use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub enum CliAction {
    Help,
    Version,
    Watch {
        log_forward: bool,
    },
    Run {
        config_path: Option<PathBuf>,
        log_forward: bool,
    },
}

pub fn parse_cli_args<I, T>(args: I) -> Result<CliAction, Box<dyn std::error::Error>>
where
    I: IntoIterator<Item = T>,
    T: AsRef<str>,
{
    let mut explicit_path: Option<PathBuf> = None;
    let mut watch = false;
    let mut log_forward = false;
    let mut iter = args.into_iter();

    while let Some(arg) = iter.next() {
        let s = arg.as_ref();
        match s {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" => return Ok(CliAction::Version),
            "-w" | "--watch" => {
                watch = true;
            }
            "--log-forward" => {
                log_forward = true;
            }
            "-c" | "--config" => {
                let val = iter
                    .next()
                    .ok_or_else(|| format!("Option '{s}' requires a path argument"))?;
                if explicit_path.is_some() {
                    return Err("Multiple configuration files specified".into());
                }
                explicit_path = Some(PathBuf::from(val.as_ref()));
            }
            s if s.starts_with('-') => {
                return Err(format!("Unknown option: '{s}'. Use --help for usage.").into());
            }
            _ => {
                if explicit_path.is_some() {
                    return Err("Multiple configuration files specified".into());
                }
                explicit_path = Some(PathBuf::from(s));
            }
        }
    }

    if watch {
        if explicit_path.is_some() {
            return Err("Option '--watch' cannot be combined with a configuration file".into());
        }
        return Ok(CliAction::Watch { log_forward });
    }

    Ok(CliAction::Run {
        config_path: explicit_path,
        log_forward,
    })
}

pub fn print_help() {
    println!(
        "Usage: keyboard-debouncer [OPTIONS] [CONFIG_PATH]\n\
         \n\
         Options:\n\
           -c, --config <PATH>  Path to configuration file\n\
           -w, --watch          Attach to the running service's live event stream\n\
               --log-forward    Log every forwarded target key event immediately\n\
           -h, --help           Print help information\n\
           -V, --version        Print version information\n\
         \n\
         If no config path is provided, looks for `debouncer.conf` in the current directory,\n\
         or `/etc/debouncer.conf`."
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_cli_args_empty() {
        let res = parse_cli_args(Vec::<&str>::new()).unwrap();
        assert_eq!(
            res,
            CliAction::Run {
                config_path: None,
                log_forward: false
            }
        );
    }

    #[test]
    fn test_parse_cli_args_positional() {
        let res = parse_cli_args(vec!["/custom/path.conf"]).unwrap();
        assert_eq!(
            res,
            CliAction::Run {
                config_path: Some(PathBuf::from("/custom/path.conf")),
                log_forward: false,
            }
        );
    }

    #[test]
    fn test_parse_cli_args_long_flag() {
        let res = parse_cli_args(vec!["--config", "/etc/debouncer.conf"]).unwrap();
        assert_eq!(
            res,
            CliAction::Run {
                config_path: Some(PathBuf::from("/etc/debouncer.conf")),
                log_forward: false,
            }
        );
    }

    #[test]
    fn test_parse_cli_args_short_flag() {
        let res = parse_cli_args(vec!["-c", "/etc/debouncer.conf"]).unwrap();
        assert_eq!(
            res,
            CliAction::Run {
                config_path: Some(PathBuf::from("/etc/debouncer.conf")),
                log_forward: false,
            }
        );
    }

    #[test]
    fn test_parse_cli_args_watch_and_log_forward() {
        assert_eq!(
            parse_cli_args(vec!["--watch"]).unwrap(),
            CliAction::Watch { log_forward: false }
        );
        assert_eq!(
            parse_cli_args(vec!["-w", "--log-forward"]).unwrap(),
            CliAction::Watch { log_forward: true }
        );
        assert_eq!(
            parse_cli_args(vec!["--log-forward"]).unwrap(),
            CliAction::Run {
                config_path: None,
                log_forward: true
            }
        );
        assert!(parse_cli_args(vec!["--watch", "/etc/debouncer.conf"]).is_err());
        assert!(parse_cli_args(vec!["-w", "-c", "/etc/debouncer.conf"]).is_err());
    }

    #[test]
    fn test_parse_cli_args_help() {
        assert_eq!(parse_cli_args(vec!["-h"]).unwrap(), CliAction::Help);
        assert_eq!(parse_cli_args(vec!["--help"]).unwrap(), CliAction::Help);
    }

    #[test]
    fn test_parse_cli_args_version() {
        assert_eq!(parse_cli_args(vec!["-V"]).unwrap(), CliAction::Version);
        assert_eq!(
            parse_cli_args(vec!["--version"]).unwrap(),
            CliAction::Version
        );
    }

    #[test]
    fn test_parse_cli_args_missing_flag_value() {
        assert!(parse_cli_args(vec!["--config"]).is_err());
        assert!(parse_cli_args(vec!["-c"]).is_err());
    }

    #[test]
    fn test_parse_cli_args_unknown_flag() {
        assert!(parse_cli_args(vec!["--unknown"]).is_err());
        assert!(parse_cli_args(vec!["-u"]).is_err());
    }

    #[test]
    fn test_parse_cli_args_multiple_paths() {
        assert!(parse_cli_args(vec!["conf1.conf", "conf2.conf"]).is_err());
        assert!(parse_cli_args(vec!["--config", "conf1.conf", "conf2.conf"]).is_err());
        assert!(parse_cli_args(vec!["conf1.conf", "-c", "conf2.conf"]).is_err());
    }
}
