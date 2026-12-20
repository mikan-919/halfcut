#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::ExitCode;

use halfcut_engine::HalfcutEngine;
use halfcut_format::ZbtSessionDelta;
use halfcut_ipc::default_endpoint;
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

fn print_usage() {
    eprintln!(
        "Usage: halfcutd [OPTIONS]\n\
         Options:\n\
           --endpoint <addr>          TCP addr (default: 127.0.0.1:41919) or unix:// path\n\
           --model <path.hcpt>        Load model checkpoint (.hcpt)\n\
           --micro                    Initialize random micro engine (default if no .hcpt found)\n\
           --default-user-delta       Load & auto-save per-user ZBT delta in LOCALAPPDATA / XDG_DATA_HOME\n\
           --load-delta <path.hczbt>  Load ZBT delta state on startup\n\
           --auto-save-delta <path>   Save ZBT delta state on graceful shutdown\n\
           -h, --help                 Show this help message"
    );
}

fn run() -> Result<(), String> {
    let cli = parse_args(std::env::args().skip(1))?;
    if cli.help {
        print_usage();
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

    run_server_with_model_path(config, engine, model_label)
        .map_err(|e| format!("halfcutd failed: {e}"))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
