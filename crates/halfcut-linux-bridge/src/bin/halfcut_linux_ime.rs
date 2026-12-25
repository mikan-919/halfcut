//! Halfcut Linux bridge binary for Fcitx5 stdio addon and IBus component integration.

#![forbid(unsafe_code)]

use std::env;
use std::process::ExitCode;

use halfcut_ipc::{IpcRequest, IpcResponse, default_endpoint};
use halfcut_linux_bridge::{
    BridgeBackend, HALFCUT_LINUX_BIN_NAME, IpcBridgeBackend, LinuxStdioBridge,
    generate_fcitx5_addon_conf, generate_ibus_component_xml,
};

enum Mode {
    Fcitx5Stdio,
    Ibus,
    PrintFcitx5Conf,
    PrintIbusXml,
    Help,
}

struct CliArgs {
    mode: Mode,
    endpoint: String,
    bin_path: String,
}

fn default_bin_path() -> String {
    env::current_exe()
        .ok()
        .and_then(|p| p.to_str().map(str::to_owned))
        .unwrap_or_else(|| HALFCUT_LINUX_BIN_NAME.to_string())
}

fn parse_args(args: &[String]) -> Result<CliArgs, String> {
    let mut mode: Option<Mode> = None;
    let mut endpoint: Option<String> = None;
    let mut bin_path: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--fcitx5-stdio" => {
                mode = Some(Mode::Fcitx5Stdio);
            }
            "--ibus" => {
                mode = Some(Mode::Ibus);
            }
            "--print-fcitx5-conf" => {
                mode = Some(Mode::PrintFcitx5Conf);
            }
            "--print-ibus-xml" => {
                mode = Some(Mode::PrintIbusXml);
            }
            "--endpoint" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--endpoint requires a value".to_string())?;
                endpoint = Some(val.clone());
            }
            "--bin" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--bin requires a path".to_string())?;
                bin_path = Some(val.clone());
            }
            "--help" | "-h" => {
                mode = Some(Mode::Help);
            }
            other => {
                return Err(format!("unknown argument: {other}"));
            }
        }
        i += 1;
    }

    Ok(CliArgs {
        mode: mode.unwrap_or(Mode::Help),
        endpoint: endpoint.unwrap_or_else(default_endpoint),
        bin_path: bin_path.unwrap_or_else(default_bin_path),
    })
}

fn usage() -> &'static str {
    "Usage: halfcut-linux-ime <MODE> [OPTIONS]\n\
     \n\
     Modes:\n\
       --fcitx5-stdio       Run JSON-RPC / TSV stdio bridge for the Fcitx5 C++ addon\n\
       --ibus               Connect to halfcutd, verify health, and run IBus stdio bridge\n\
       --print-fcitx5-conf  Print Fcitx5 addon configuration to stdout\n\
       --print-ibus-xml     Print IBus component XML descriptor to stdout\n\
       --help, -h           Show this help text\n\
     \n\
     Options:\n\
       --endpoint <ep>      Daemon IPC endpoint (default: HALFCUT_ENDPOINT or unix socket)\n\
       --bin <path>         Binary path emitted by --print-fcitx5-conf / --print-ibus-xml\n"
}

fn run_fcitx5_stdio(endpoint: &str) -> Result<(), String> {
    let mut bridge = LinuxStdioBridge::connect(endpoint)
        .map_err(|e| format!("failed to connect to halfcutd at {endpoint}: {e}"))?;
    bridge
        .run_stdio()
        .map_err(|e| format!("fcitx5 stdio bridge failed: {e}"))
}

fn run_ibus(endpoint: &str) -> Result<(), String> {
    let mut backend = IpcBridgeBackend::connect(endpoint)
        .map_err(|e| format!("failed to connect to halfcutd at {endpoint}: {e}"))?;
    match backend.call(&IpcRequest::Ping) {
        Ok(IpcResponse::Pong) => {}
        Ok(IpcResponse::Error(msg)) => {
            return Err(format!("halfcutd rejected ping at {endpoint}: {msg}"));
        }
        Ok(other) => {
            return Err(format!(
                "unexpected response from halfcutd ping at {endpoint}: {other:?}"
            ));
        }
        Err(e) => {
            return Err(format!("halfcutd health check failed at {endpoint}: {e}"));
        }
    }

    let mut bridge = LinuxStdioBridge::new(backend);
    bridge
        .run_stdio()
        .map_err(|e| format!("ibus stdio bridge failed: {e}"))
}

fn main() -> ExitCode {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let cli = match parse_args(&raw_args) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("error: {msg}\n\n{}", usage());
            return ExitCode::FAILURE;
        }
    };

    let result = match cli.mode {
        Mode::Help => {
            print!("{}", usage());
            Ok(())
        }
        Mode::PrintFcitx5Conf => {
            print!("{}", generate_fcitx5_addon_conf(&cli.bin_path, &cli.endpoint));
            Ok(())
        }
        Mode::PrintIbusXml => {
            print!("{}", generate_ibus_component_xml(&cli.bin_path, &cli.endpoint));
            Ok(())
        }
        Mode::Fcitx5Stdio => run_fcitx5_stdio(&cli.endpoint),
        Mode::Ibus => run_ibus(&cli.endpoint),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("halfcut-linux-ime: {msg}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_cli_modes_and_flags() {
        let a = parse_args(&[
            "--fcitx5-stdio".to_string(),
            "--endpoint".to_string(),
            "unix:///tmp/h.sock".to_string(),
        ])
        .unwrap();
        assert!(matches!(a.mode, Mode::Fcitx5Stdio));
        assert_eq!(a.endpoint, "unix:///tmp/h.sock");

        let b = parse_args(&[
            "--print-ibus-xml".to_string(),
            "--bin".to_string(),
            "/usr/local/bin/halfcut-linux-ime".to_string(),
        ])
        .unwrap();
        assert!(matches!(b.mode, Mode::PrintIbusXml));
        assert_eq!(b.bin_path, "/usr/local/bin/halfcut-linux-ime");

        let c = parse_args(&["--ibus".to_string()]).unwrap();
        assert!(matches!(c.mode, Mode::Ibus));

        assert!(parse_args(&["--unknown".to_string()]).is_err());
        assert!(parse_args(&["--endpoint".to_string()]).is_err());
    }
}
