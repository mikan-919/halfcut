#![cfg_attr(not(any(target_os = "windows", unix)), forbid(unsafe_code))]
#![cfg_attr(any(target_os = "windows", unix), deny(unsafe_code))]
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
mod win_tray;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use halfcut_engine::HalfcutEngine;
use halfcut_format::ZbtSessionDelta;
use halfcut_ipc::{IpcClient, IpcRequest, IpcResponse, default_endpoint};
use halfcutd::{
    DaemonConfig, RunningDaemon, default_auth_token, default_user_delta_path,
    discover_default_model_path,
};

const DEFAULT_MICRO_SEED: u64 = 20261220;

#[cfg(unix)]
mod unix_signal {
    use std::sync::atomic::{AtomicBool, Ordering};

    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;

    static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

    extern "C" fn handle_signal(_sig: i32) {
        SHUTDOWN_REQUESTED.store(true, Ordering::Release);
    }

    #[allow(unsafe_code)]
    pub fn install_shutdown_handlers() {
        unsafe extern "C" {
            fn signal(signum: i32, handler: extern "C" fn(i32)) -> usize;
        }
        // SAFETY: `handle_signal` only performs an atomic store to a static AtomicBool,
        // which is async-signal-safe per POSIX.
        unsafe {
            let _ = signal(SIGTERM, handle_signal);
            let _ = signal(SIGINT, handle_signal);
        }
    }

    pub fn is_shutdown_requested() -> bool {
        SHUTDOWN_REQUESTED.load(Ordering::Acquire)
    }
}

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
           --endpoint <addr>          IPC endpoint (default: Named Pipe on Windows / Unix socket on Unix)\n\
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

fn apply_platform_timezone(daemon: &RunningDaemon) {
    #[cfg(target_os = "windows")]
    if let Some(offset_secs) = win_tray::detect_windows_tz_offset_secs() {
        if let Ok(mut guard) = daemon.core.lock() {
            guard.set_tz_offset_secs(offset_secs);
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = daemon;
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
        eprintln!(
            "halfcutd: warning: no .hcpt model checkpoint found (searched HALFCUT_MODEL, models/, executable ancestors, LOCALAPPDATA/ProgramFiles); falling back to untrained random micro engine (seed {DEFAULT_MICRO_SEED})"
        );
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
        if load_delta.is_none() {
            load_delta = Some(default_delta.clone());
        }
        if auto_save_delta.is_none() {
            auto_save_delta = Some(default_delta);
        }
    }

    if let Some(ref delta_path) = load_delta {
        match ZbtSessionDelta::load_from_file_or_backup(delta_path) {
            Ok(Some(delta)) => {
                if let Err(err) = engine.import_zbt_delta(&delta) {
                    eprintln!(
                        "halfcutd: warning: failed to import ZBT delta {}: {err}",
                        delta_path.display()
                    );
                }
            }
            Ok(None) => {}
            Err(err) => {
                eprintln!(
                    "halfcutd: warning: failed to load ZBT delta {}: {err}; continuing with clean state",
                    delta_path.display()
                );
            }
        }
    }

    let config = DaemonConfig {
        endpoint: cli.endpoint,
        auto_save_delta,
        auth_token: default_auth_token(),
    };

    let daemon = RunningDaemon::start(config, engine, model_label)
        .map_err(|e| format!("halfcutd failed: {e}"))?;
    apply_platform_timezone(&daemon);

    #[cfg(target_os = "windows")]
    if !cli.no_tray {
        return win_tray::run_with_system_tray(daemon, cli.open_settings);
    }

    #[cfg(unix)]
    {
        unix_signal::install_shutdown_handlers();
        while !daemon.shutdown.load(std::sync::atomic::Ordering::Acquire) {
            if unix_signal::is_shutdown_requested() {
                eprintln!("halfcutd: received shutdown signal; saving user state and exiting");
                daemon.request_shutdown_and_save();
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        daemon.join();
        Ok(())
    }

    #[cfg(not(unix))]
    {
        daemon.join();
        Ok(())
    }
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
