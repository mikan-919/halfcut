#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::ExitCode;

use halfcut_engine::HalfcutEngine;
use halfcut_format::ZbtSessionDelta;
use halfcut_ipc::default_endpoint;
use halfcutd::{DaemonConfig, run_server};

const DEFAULT_MICRO_SEED: u64 = 20261220;

struct CliArgs {
    endpoint: String,
    model: Option<PathBuf>,
    micro: bool,
    load_delta: Option<PathBuf>,
    auto_save_delta: Option<PathBuf>,
    help: bool,
}

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<CliArgs, String> {
    let mut cli = CliArgs {
        endpoint: default_endpoint(),
        model: None,
        micro: false,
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
           --micro                    Initialize random micro engine (default if --model omitted)\n\
           --load-delta <path.hczbt>  Load ZBT delta state on startup\n\
           --auto-save-delta <path>   Save ZBT delta state on graceful shutdown\n\
           -h, --help                 Show this help message"
    );
}

fn discover_default_model_path() -> Option<PathBuf> {
    if let Ok(env_path) = std::env::var("HALFCUT_MODEL")
        && !env_path.is_empty()
    {
        let p = PathBuf::from(env_path);
        if p.is_file() {
            return Some(p);
        }
    }
    for rel in [
        "models/galois_03a_mini8m_i8.hcpt",
        "models/galois_03a_mini8m_bf16.hcpt",
    ] {
        let p = PathBuf::from(rel);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn run() -> Result<(), String> {
    let cli = parse_args(std::env::args().skip(1))?;
    if cli.help {
        print_usage();
        return Ok(());
    }

    let mut engine = if cli.micro {
        HalfcutEngine::new_random_micro(DEFAULT_MICRO_SEED)
    } else if let Some(ref model_path) = cli.model {
        HalfcutEngine::load_hcpt_file(model_path)?
    } else if let Some(default_path) = discover_default_model_path() {
        HalfcutEngine::load_hcpt_file(&default_path)?
    } else {
        HalfcutEngine::new_random_micro(DEFAULT_MICRO_SEED)
    };

    if let Some(ref delta_path) = cli.load_delta {
        let delta = ZbtSessionDelta::load_from_file(delta_path).map_err(|e| e.to_string())?;
        engine.import_zbt_delta(&delta)?;
    }

    let config = DaemonConfig {
        endpoint: cli.endpoint,
        auto_save_delta: cli.auto_save_delta,
    };

    run_server(config, engine).map_err(|e| format!("halfcutd failed: {e}"))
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
