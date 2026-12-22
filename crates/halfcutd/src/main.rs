#![cfg_attr(not(target_os = "windows"), forbid(unsafe_code))]
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
mod win_settings;
#[cfg(target_os = "windows")]
mod win_tray;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use halfcut_engine::HalfcutEngine;
use halfcut_format::ZbtSessionDelta;
use halfcut_ipc::{IpcClient, IpcRequest, IpcResponse, default_endpoint};
#[cfg(target_os = "windows")]
use halfcutd::RunningDaemon;
use halfcutd::{
    DaemonConfig, default_user_delta_path, discover_default_model_path, run_server_with_model_path,
};

const DEFAULT_MICRO_SEED: u64 = 20261220;

struct CliArgs {
    endpoint: String,
    model: Option<PathBuf>,
    micro: bool,
    default_user_delta: bool,
    load_delta: Option<PathBuf>,
    auto_save_delta: Option<PathBuf>,
    no_tray: bool,
    open_settings: bool,
    help: bool,
}

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<CliArgs, String> {
    let mut cli = CliArgs {
        endpoint: default_endpoint(),
        model: None,
        micro: false,
        default_user_delta: false,
        load_delta: None,
        auto_save_delta: None,
        no_tray: false,
        open_settings: false,
        help: false,
    };

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--endpoint" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "--endpoint requires an address argument".to_string())?;
                cli.endpoint = val;
            }
            "--model" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "--model requires a path argument".to_string())?;
                cli.model = Some(PathBuf::from(val));
            }
            "--micro" => {
                cli.micro = true;
            }
            "--default-user-delta" => {
                cli.default_user_delta = true;
            }
            "--load-delta" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "--load-delta requires a path argument".to_string())?;
                cli.load_delta = Some(PathBuf::from(val));
            }
            "--auto-save-delta" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "--auto-save-delta requires a path argument".to_string())?;
                cli.auto_save_delta = Some(PathBuf::from(val));
            }
            "--no-tray" => {
                cli.no_tray = true;
            }
            "--settings" => {
                cli.open_settings = true;
            }
            "--help" | "-h" => {
                cli.help = true;
            }
            other => {
                return Err(format!("unknown argument: {other}"));
            }
        }
    }

    Ok(cli)
}

fn attach_cli_console_if_needed() {
    #[cfg(target_os = "windows")]
    win_tray::attach_parent_console_for_cli_output();
}

fn print_usage() {
    attach_cli_console_if_needed();
    eprintln!(
        "Usage: halfcutd [OPTIONS]\n\
         Options:\n\
           --endpoint <addr>          TCP addr (default: 127.0.0.1:41919) or unix:// path\n\
           --model <path.hcpt>        Load model checkpoint (.hcpt)\n\
           --micro                    Initialize random micro engine (default if no .hcpt found)\n\
           --default-user-delta       Load & auto-save per-user ZBT delta in LOCALAPPDATA / XDG_DATA_HOME\n\
           --load-delta <path.hczbt>  Load ZBT delta state on startup\n\
           --auto-save-delta <path>   Save ZBT delta state on graceful shutdown\n\
           --settings                 Open Windows 11 Fluent Settings window immediately\n\
           --no-tray                  Disable Windows system tray icon (headless server mode)\n\
           -h, --help                 Show this help message"
    );
}

fn is_already_serving(endpoint: &str) -> bool {
    if endpoint.ends_with(":0") {
        return false;
    }
    if let Ok(mut client) = IpcClient::connect_with_timeout(
        endpoint,
        Duration::from_millis(40),
        Some(Duration::from_millis(120)),
    ) {
        return matches!(client.call(&IpcRequest::Ping), Ok(IpcResponse::Pong));
    }
    false
}

fn run() -> Result<(), String> {
    let cli = match parse_args(std::env::args().skip(1)) {
        Ok(c) => c,
        Err(err) => {
            attach_cli_console_if_needed();
            return Err(err);
        }
    };
    if cli.help {
        print_usage();
        return Ok(());
    }

    // Idempotent single-instance guard: if halfcutd is already active on this endpoint,
    // exit cleanly without loading another 67 MiB dictionary or creating a duplicate tray icon
    // (forwarding `--settings` to open/focus the active Fluent Settings window if requested).
    if is_already_serving(&cli.endpoint) {
        #[cfg(target_os = "windows")]
        if cli.open_settings {
            let _ = win_tray::notify_existing_tray_open_settings();
        }
        return Ok(());
    }

    let (mut engine, model_label) = if cli.micro {
        (
            HalfcutEngine::new_random_micro(DEFAULT_MICRO_SEED),
            format!("<micro:{DEFAULT_MICRO_SEED}>"),
        )
    } else if let Some(ref model_path) = cli.model {
        (
            HalfcutEngine::load_hcpt_file(model_path)?,
            model_path.to_string_lossy().into_owned(),
        )
    } else if let Some(default_path) = discover_default_model_path() {
        (
            HalfcutEngine::load_hcpt_file(&default_path)?,
            default_path.to_string_lossy().into_owned(),
        )
    } else {
        (
            HalfcutEngine::new_random_micro(DEFAULT_MICRO_SEED),
            format!("<micro:{DEFAULT_MICRO_SEED}>"),
        )
    };

    let mut load_delta = cli.load_delta;
    let mut auto_save_delta = cli.auto_save_delta;
    if cli.default_user_delta
        && let Some(default_delta) = default_user_delta_path()
    {
        if load_delta.is_none() && default_delta.is_file() {
            load_delta = Some(default_delta.clone());
        }
        if auto_save_delta.is_none() {
            auto_save_delta = Some(default_delta);
        }
    }

    if let Some(ref delta_path) = load_delta
        && delta_path.is_file()
    {
        let delta = ZbtSessionDelta::load_from_file(delta_path).map_err(|e| e.to_string())?;
        let _ = engine.import_zbt_delta(&delta);
    }

    let config = DaemonConfig {
        endpoint: cli.endpoint,
        auto_save_delta,
    };

    #[cfg(target_os = "windows")]
    if !cli.no_tray {
        let daemon = RunningDaemon::start(config, engine, model_label)
            .map_err(|e| format!("halfcutd failed: {e}"))?;
        return win_tray::run_with_system_tray(daemon, cli.open_settings);
    }

    run_server_with_model_path(config, engine, model_label)
        .map_err(|e| format!("halfcutd failed: {e}"))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            attach_cli_console_if_needed();
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_cli_flags_including_no_tray() {
        let parsed = parse_args([
            "--default-user-delta".to_string(),
            "--no-tray".to_string(),
            "--settings".to_string(),
            "--endpoint".to_string(),
            "127.0.0.1:41920".to_string(),
        ])
        .expect("valid args");
        assert!(parsed.default_user_delta);
        assert!(parsed.no_tray);
        assert!(parsed.open_settings);
        assert_eq!(parsed.endpoint, "127.0.0.1:41920");
        assert!(!parsed.help);
    }
}
