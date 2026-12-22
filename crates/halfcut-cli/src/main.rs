//! `halfcut` CLI: convert, verify (5 gates), bench (4 categories), dump-micro,
//! and live daemon lifecycle / hot-reload management (`daemon-status`, `reload-model`, `daemon-stop`).

#![forbid(unsafe_code)]

mod bench;
mod metrics;
mod verify;

use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use halfcut_engine::{ConvertOptions, HalfcutEngine};
use halfcut_ime::ImeSession;
use halfcut_ime::lattice::{MozcLatticeDict, discover_default_dict_path};
use halfcut_ipc::{IpcClient, IpcRequest, IpcResponse, default_endpoint};

const DEFAULT_MICRO_SEED: u64 = 0x4841_4c46_4355_5431; // "HALFCUT1"

#[derive(Clone, Debug, PartialEq, Eq)]
enum Command {
    Convert {
        model: Option<String>,
        daemon: Option<String>,
        top_k: usize,
        commit: bool,
        clauses: Vec<String>,
    },
    Verify {
        model: Option<String>,
    },
    Bench {
        model: Option<String>,
        iters: usize,
    },
    DumpMicro {
        out_path: String,
    },
    BuildDict {
        mozc_dir: String,
        scowl_dir: Option<String>,
        out_path: String,
    },
    DaemonStatus {
        daemon: Option<String>,
    },
    ReloadModel {
        daemon: Option<String>,
        model: Option<String>,
    },
    DaemonStop {
        daemon: Option<String>,
    },
    SelfUpdate {
        check_only: bool,
        tag: String,
        repo: String,
    },
    Help,
}

fn usage() -> &'static str {
    "halfcut - Zero-dependency O(1)-memory neural Japanese IME CLI

USAGE:
  halfcut convert       [--model <path.hcpt>] [--daemon <endpoint>] [--top-k 4] [--commit] <raw_keys...>
  halfcut verify        [--model <path.hcpt>]
  halfcut bench         [--model <path.hcpt>] [--iters 20]
  halfcut dump-micro    <out.hcpt>
  halfcut build-dict    --mozc-dir <dictionary_oss_dir> [--scowl-dir <scowl_final_dir>] [--out models/halfcut_mozc.hcdict]
  halfcut daemon-status [--daemon <endpoint>]
  halfcut reload-model  [--daemon <endpoint>] [--model <path.hcpt>]
  halfcut daemon-stop   [--daemon <endpoint>]
  halfcut self-update   [--check] [--tag <latest|vX.Y.Z>] [--repo mikan-919/halfcut]
"
}

fn parse_args(args: &[String]) -> Result<Command, String> {
    if args.is_empty() {
        return Ok(Command::Help);
    }

    match args[0].as_str() {
        "-h" | "--help" | "help" => Ok(Command::Help),
        "convert" => parse_convert(&args[1..]),
        "verify" => parse_verify(&args[1..]),
        "bench" => parse_bench(&args[1..]),
        "dump-micro" => {
            if args.len() != 2 {
                return Err("dump-micro requires exactly one <out.hcpt> argument".to_string());
            }
            Ok(Command::DumpMicro {
                out_path: args[1].clone(),
            })
        }
        "build-dict" => parse_build_dict(&args[1..]),
        "daemon-status" => parse_daemon_only("daemon-status", &args[1..])
            .map(|daemon| Command::DaemonStatus { daemon }),
        "reload-model" => parse_reload_model(&args[1..]),
        "daemon-stop" => parse_daemon_only("daemon-stop", &args[1..])
            .map(|daemon| Command::DaemonStop { daemon }),
        "self-update" | "update" => parse_self_update(&args[1..]),
        other => Err(format!("unknown subcommand: {other}")),
    }
}

fn parse_build_dict(args: &[String]) -> Result<Command, String> {
    let mut mozc_dir: Option<String> = None;
    let mut scowl_dir: Option<String> = None;
    let mut out_path = "models/halfcut_mozc.hcdict".to_string();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--mozc-dir" => {
                i += 1;
                mozc_dir = Some(
                    args.get(i)
                        .ok_or_else(|| "--mozc-dir requires a directory path".to_string())?
                        .clone(),
                );
            }
            "--scowl-dir" => {
                i += 1;
                scowl_dir = Some(
                    args.get(i)
                        .ok_or_else(|| {
                            "--scowl-dir requires a SCOWL final/ directory path".to_string()
                        })?
                        .clone(),
                );
            }
            "--out" => {
                i += 1;
                out_path = args
                    .get(i)
                    .ok_or_else(|| "--out requires an output .hcdict path".to_string())?
                    .clone();
            }
            other => return Err(format!("unknown argument for build-dict: {other}")),
        }
        i += 1;
    }
    let mozc_dir = mozc_dir.ok_or_else(|| "build-dict requires --mozc-dir <dir>".to_string())?;
    Ok(Command::BuildDict {
        mozc_dir,
        scowl_dir,
        out_path,
    })
}

fn parse_daemon_only(subcmd: &str, args: &[String]) -> Result<Option<String>, String> {
    let mut daemon = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--daemon" => {
                i += 1;
                daemon = Some(
                    args.get(i)
                        .ok_or_else(|| "--daemon requires an endpoint".to_string())?
                        .clone(),
                );
            }
            other => return Err(format!("unknown argument for {subcmd}: {other}")),
        }
        i += 1;
    }
    Ok(daemon)
}

fn parse_self_update(args: &[String]) -> Result<Command, String> {
    let mut check_only = false;
    let mut tag = "latest".to_string();
    let mut repo = "mikan-919/halfcut".to_string();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--check" => {
                check_only = true;
            }
            "--tag" => {
                i += 1;
                tag = args
                    .get(i)
                    .ok_or_else(|| {
                        "--tag requires a release tag (e.g. latest or v0.1.19)".to_string()
                    })?
                    .clone();
            }
            "--repo" => {
                i += 1;
                repo = args
                    .get(i)
                    .ok_or_else(|| "--repo requires an <owner/name> argument".to_string())?
                    .clone();
            }
            other => return Err(format!("unknown self-update flag: {other}")),
        }
        i += 1;
    }
    Ok(Command::SelfUpdate {
        check_only,
        tag,
        repo,
    })
}

fn parse_reload_model(args: &[String]) -> Result<Command, String> {
    let mut daemon = None;
    let mut model = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--daemon" => {
                i += 1;
                daemon = Some(
                    args.get(i)
                        .ok_or_else(|| "--daemon requires an endpoint".to_string())?
                        .clone(),
                );
            }
            "--model" => {
                i += 1;
                model = Some(
                    args.get(i)
                        .ok_or_else(|| "--model requires a path".to_string())?
                        .clone(),
                );
            }
            other => return Err(format!("unknown argument for reload-model: {other}")),
        }
        i += 1;
    }
    Ok(Command::ReloadModel { daemon, model })
}

fn parse_convert(args: &[String]) -> Result<Command, String> {
    let mut model = None;
    let mut daemon = None;
    let mut top_k = 4usize;
    let mut commit = false;
    let mut clauses = Vec::new();
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--model" => {
                i += 1;
                model = Some(
                    args.get(i)
                        .ok_or_else(|| "--model requires a path".to_string())?
                        .clone(),
                );
            }
            "--daemon" => {
                i += 1;
                daemon = Some(
                    args.get(i)
                        .ok_or_else(|| "--daemon requires an endpoint".to_string())?
                        .clone(),
                );
            }
            "--top-k" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or_else(|| "--top-k requires a positive integer".to_string())?;
                top_k = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --top-k value: {raw}"))?;
                if top_k == 0 {
                    return Err("--top-k must be >= 1".to_string());
                }
            }
            "--commit" => commit = true,
            "--" => {
                clauses.extend(args[i + 1..].iter().cloned());
                break;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown flag for convert: {flag}"));
            }
            clause => clauses.push(clause.to_string()),
        }
        i += 1;
    }

    if clauses.is_empty() {
        return Err("convert requires at least one <raw_keys> clause".to_string());
    }

    Ok(Command::Convert {
        model,
        daemon,
        top_k,
        commit,
        clauses,
    })
}

fn parse_verify(args: &[String]) -> Result<Command, String> {
    let mut model = None;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--model" => {
                i += 1;
                model = Some(
                    args.get(i)
                        .ok_or_else(|| "--model requires a path".to_string())?
                        .clone(),
                );
            }
            other => return Err(format!("unknown argument for verify: {other}")),
        }
        i += 1;
    }

    Ok(Command::Verify { model })
}

fn parse_bench(args: &[String]) -> Result<Command, String> {
    let mut model = None;
    let mut iters = 20usize;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--model" => {
                i += 1;
                model = Some(
                    args.get(i)
                        .ok_or_else(|| "--model requires a path".to_string())?
                        .clone(),
                );
            }
            "--iters" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or_else(|| "--iters requires a positive integer".to_string())?;
                iters = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --iters value: {raw}"))?;
                if iters == 0 {
                    return Err("--iters must be >= 1".to_string());
                }
            }
            other => return Err(format!("unknown argument for bench: {other}")),
        }
        i += 1;
    }

    Ok(Command::Bench { model, iters })
}

fn discover_default_model_path() -> Option<PathBuf> {
    if let Ok(env_path) = env::var("HALFCUT_MODEL")
        && !env_path.is_empty()
    {
        let p = PathBuf::from(env_path);
        if p.is_file() {
            return Some(p);
        }
    }
    let rel_candidates = [
        "models/galois_03a_mini8m_i8.hcpt",
        "models/galois_03a_mini8m_bf16.hcpt",
    ];
    for rel in rel_candidates {
        let p = Path::new(rel);
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    if let Ok(exe) = env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(4) {
            for rel in rel_candidates {
                let p = ancestor.join(rel);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    for env_key in ["LOCALAPPDATA", "ProgramFiles"] {
        if let Some(base) = env::var_os(env_key)
            && !base.is_empty()
        {
            let root = PathBuf::from(base).join("halfcut");
            for rel in rel_candidates {
                let p = root.join(rel);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn load_engine(model: Option<&str>) -> Result<HalfcutEngine, String> {
    match model {
        Some(path) => HalfcutEngine::load_hcpt_file(Path::new(path)),
        None => {
            if let Some(default_path) = discover_default_model_path() {
                HalfcutEngine::load_hcpt_file(&default_path)
            } else {
                Ok(HalfcutEngine::new_random_micro(DEFAULT_MICRO_SEED))
            }
        }
    }
}

fn run_convert(
    model: Option<&str>,
    daemon: Option<&str>,
    top_k: usize,
    commit: bool,
    clauses: &[String],
) -> Result<(), String> {
    if let Some(endpoint) = daemon {
        let mut client = IpcClient::connect(endpoint).map_err(|e| e.to_string())?;
        let top_k_u8 = top_k.min(u8::MAX as usize) as u8;
        for clause in clauses {
            let start = Instant::now();
            let resp = client.call(&IpcRequest::ConvertOnce {
                raw_keys: clause.clone(),
                top_k: top_k_u8,
            })?;
            let latency_ms = start.elapsed().as_secs_f64() * 1000.0;

            match resp {
                IpcResponse::Candidates(cands) => {
                    println!("clause: {clause} (daemon={endpoint}, latency={latency_ms:.3} ms)");
                    for (idx, c) in cands.iter().enumerate() {
                        println!("  [{}] {}", idx + 1, c);
                    }
                    if commit && let Some(top) = cands.first() {
                        let _ = client.call(&IpcRequest::CommitExplicit {
                            raw_keys: clause.clone(),
                            committed_text: top.clone(),
                        })?;
                    }
                }
                IpcResponse::Error(msg) => return Err(format!("daemon error: {msg}")),
                other => return Err(format!("unexpected daemon response: {other:?}")),
            }
        }
        return Ok(());
    }

    let engine = load_engine(model)?;
    let dict = discover_default_dict_path()
        .and_then(|p| MozcLatticeDict::load_from_file(&p).ok())
        .map(Arc::new);
    let opts = ConvertOptions {
        top_k,
        ..ConvertOptions::default()
    };
    let mut session = ImeSession::with_options_and_dict(engine, opts, dict);

    for clause in clauses {
        let start = Instant::now();
        let cands = session.convert_once(clause, top_k);
        let latency_ms = start.elapsed().as_secs_f64() * 1000.0;

        println!("clause: {clause} (standalone, latency={latency_ms:.3} ms)");
        for (idx, c) in cands.iter().enumerate() {
            println!("  [{}] {}", idx + 1, c);
        }

        if commit && let Some(top) = cands.first() {
            session.commit_explicit(clause, top);
        }
    }

    Ok(())
}

fn run_verify(model: Option<&str>) -> Result<bool, String> {
    let engine = load_engine(model)?;
    let results = verify::run_all_gates(&engine);
    let mut all_passed = true;

    for gate in &results {
        let status = if gate.passed { "PASS" } else { "FAIL" };
        if !gate.passed {
            all_passed = false;
        }
        println!("[{status}] {} {} -- {}", gate.id, gate.name, gate.detail);
    }

    Ok(all_passed)
}

fn run_bench(model: Option<&str>, iters: usize) -> Result<(), String> {
    let engine = load_engine(model)?;
    let reports = bench::run_benchmark(&engine, iters, 4);

    println!("Halfcut Benchmark (iters={iters}, per-keystroke latency in ms)");
    println!(
        "{:<26} {:>5} {:>8} {:>10} {:>10} {:>10}",
        "Category", "Cases", "CER", "p50 ms", "p95 ms", "p99 ms"
    );
    for r in &reports {
        println!(
            "{:<26} {:>5} {:>7.2}% {:>10.4} {:>10.4} {:>10.4}",
            r.name,
            r.cases,
            r.cer * 100.0,
            r.latency.p50_ms,
            r.latency.p95_ms,
            r.latency.p99_ms
        );
    }

    Ok(())
}

fn run_dump_micro(out_path: &str) -> Result<(), String> {
    let engine = HalfcutEngine::new_random_micro(DEFAULT_MICRO_SEED);
    let bundle = engine.to_hcpt();
    bundle
        .save_to_file(Path::new(out_path))
        .map_err(|e| format!("failed to write '{out_path}': {e}"))?;
    println!("wrote micro .hcpt checkpoint to {out_path}");
    Ok(())
}

fn run_build_dict(mozc_dir: &str, scowl_dir: Option<&str>, out_path: &str) -> Result<(), String> {
    let t0 = Instant::now();
    let dict = MozcLatticeDict::compile_from_dirs(Path::new(mozc_dir), scowl_dir.map(Path::new))?;
    dict.save_to_file(Path::new(out_path))?;
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!(
        "compiled Mozc+SCOWL lattice dictionary to {} ({} JP entries, {} unique readings, {} POS IDs, {} EN words in {:.1} ms)",
        out_path,
        dict.num_entries(),
        dict.num_buckets(),
        dict.num_pos(),
        dict.num_english_words(),
        elapsed_ms
    );
    Ok(())
}

fn print_daemon_info(endpoint: &str, resp: IpcResponse) -> Result<(), String> {
    match resp {
        IpcResponse::DaemonInfo {
            version,
            model_path,
            preset,
            step,
            state_bytes,
            committed_clauses,
            zbt_updates,
        } => {
            println!("halfcutd status ({endpoint}):");
            println!("  version:           {version}");
            println!("  model_path:        {model_path}");
            println!("  preset:            {preset} (step={step})");
            println!("  state_bytes:       {state_bytes} B");
            println!("  committed_clauses: {committed_clauses}");
            println!("  zbt_updates:       {zbt_updates}");
            Ok(())
        }
        IpcResponse::Error(msg) => Err(format!("daemon error: {msg}")),
        other => Err(format!("unexpected daemon response: {other:?}")),
    }
}

fn run_daemon_status(daemon: Option<&str>) -> Result<(), String> {
    let endpoint = daemon.map(str::to_owned).unwrap_or_else(default_endpoint);
    let mut client = IpcClient::connect(&endpoint)
        .map_err(|e| format!("halfcutd is not reachable at {endpoint}: {e}"))?;
    let resp = client.call(&IpcRequest::GetDaemonInfo)?;
    print_daemon_info(&endpoint, resp)
}

fn run_reload_model(daemon: Option<&str>, model: Option<&str>) -> Result<(), String> {
    let endpoint = daemon.map(str::to_owned).unwrap_or_else(default_endpoint);
    let mut client = IpcClient::connect(&endpoint)
        .map_err(|e| format!("halfcutd is not reachable at {endpoint}: {e}"))?;
    let resp = client.call(&IpcRequest::ReloadModel {
        model_path: model.map(str::to_owned),
    })?;
    print_daemon_info(&endpoint, resp)
}

fn run_daemon_stop(daemon: Option<&str>) -> Result<(), String> {
    let endpoint = daemon.map(str::to_owned).unwrap_or_else(default_endpoint);
    let Ok(mut client) = IpcClient::connect(&endpoint) else {
        println!("halfcutd is not running ({endpoint})");
        return Ok(());
    };
    match client.call(&IpcRequest::Shutdown)? {
        IpcResponse::Ack => {
            println!("halfcutd stopped cleanly ({endpoint})");
            Ok(())
        }
        IpcResponse::Error(msg) => Err(format!("daemon shutdown error: {msg}")),
        other => Err(format!("unexpected shutdown response: {other:?}")),
    }
}

fn run_self_update(check_only: bool, tag: &str, repo: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let mut candidates = Vec::new();
        if let Ok(exe) = env::current_exe()
            && let Some(bin_dir) = exe.parent()
        {
            candidates.push(bin_dir.join("update.ps1"));
            if let Some(root_dir) = bin_dir.parent() {
                candidates.push(root_dir.join("update.ps1"));
                candidates.push(
                    root_dir
                        .join("packaging")
                        .join("windows")
                        .join("update.ps1"),
                );
            }
        }
        if let Some(pf) = env::var_os("ProgramFiles") {
            candidates.push(PathBuf::from(pf).join("halfcut").join("update.ps1"));
        }
        let script = candidates
            .into_iter()
            .find(|p| p.is_file())
            .ok_or_else(|| {
                "update.ps1 not found under Halfcut installation directory".to_string()
            })?;

        let mut cmd = std::process::Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script)
            .args(["-FromGitHub", "-Repo", repo, "-Tag", tag]);
        if check_only {
            cmd.arg("-CheckOnly");
        } else {
            cmd.arg("-SelfElevate");
        }
        let status = cmd
            .status()
            .map_err(|e| format!("failed to launch powershell.exe update.ps1: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!(
                "self-update exited with status {}",
                status.code().unwrap_or(1)
            ))
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (check_only, tag, repo);
        Err(
            "self-update is supported on Windows installations; on Linux rebuild from git or your package manager"
                .to_string(),
        )
    }
}

fn main() -> ExitCode {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let cmd = match parse_args(&raw_args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}\n\n{}", usage());
            return ExitCode::from(2);
        }
    };

    let res = match cmd {
        Command::Help => {
            print!("{}", usage());
            Ok(true)
        }
        Command::Convert {
            model,
            daemon,
            top_k,
            commit,
            clauses,
        } => {
            run_convert(model.as_deref(), daemon.as_deref(), top_k, commit, &clauses).map(|()| true)
        }
        Command::Verify { model } => run_verify(model.as_deref()),
        Command::Bench { model, iters } => run_bench(model.as_deref(), iters).map(|()| true),
        Command::DumpMicro { out_path } => run_dump_micro(&out_path).map(|()| true),
        Command::BuildDict {
            mozc_dir,
            scowl_dir,
            out_path,
        } => run_build_dict(&mozc_dir, scowl_dir.as_deref(), &out_path).map(|()| true),
        Command::DaemonStatus { daemon } => run_daemon_status(daemon.as_deref()).map(|()| true),
        Command::ReloadModel { daemon, model } => {
            run_reload_model(daemon.as_deref(), model.as_deref()).map(|()| true)
        }
        Command::DaemonStop { daemon } => run_daemon_stop(daemon.as_deref()).map(|()| true),
        Command::SelfUpdate {
            check_only,
            tag,
            repo,
        } => run_self_update(check_only, &tag, &repo).map(|()| true),
    };

    match res {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec_str(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn cli_arg_parsing_covers_all_subcommands() {
        assert_eq!(parse_args(&[]), Ok(Command::Help));
        assert_eq!(
            parse_args(&vec_str(&["convert", "--top-k", "3", "--commit", "kntw"])),
            Ok(Command::Convert {
                model: None,
                daemon: None,
                top_k: 3,
                commit: true,
                clauses: vec_str(&["kntw"]),
            })
        );
        assert_eq!(
            parse_args(&vec_str(&["verify", "--model", "a.hcpt"])),
            Ok(Command::Verify {
                model: Some("a.hcpt".to_string())
            })
        );
        assert_eq!(
            parse_args(&vec_str(&["bench", "--iters", "5"])),
            Ok(Command::Bench {
                model: None,
                iters: 5
            })
        );
        assert_eq!(
            parse_args(&vec_str(&["dump-micro", "/tmp/m.hcpt"])),
            Ok(Command::DumpMicro {
                out_path: "/tmp/m.hcpt".to_string()
            })
        );
        assert_eq!(
            parse_args(&vec_str(&["daemon-status", "--daemon", "127.0.0.1:41919"])),
            Ok(Command::DaemonStatus {
                daemon: Some("127.0.0.1:41919".to_string())
            })
        );
        assert_eq!(
            parse_args(&vec_str(&[
                "reload-model",
                "--daemon",
                "127.0.0.1:41919",
                "--model",
                "models/new.hcpt"
            ])),
            Ok(Command::ReloadModel {
                daemon: Some("127.0.0.1:41919".to_string()),
                model: Some("models/new.hcpt".to_string()),
            })
        );
        assert_eq!(
            parse_args(&vec_str(&["daemon-stop"])),
            Ok(Command::DaemonStop { daemon: None })
        );
        assert_eq!(
            parse_args(&vec_str(&["self-update", "--check", "--tag", "v0.1.19"])),
            Ok(Command::SelfUpdate {
                check_only: true,
                tag: "v0.1.19".to_string(),
                repo: "mikan-919/halfcut".to_string(),
            })
        );
        assert!(parse_args(&vec_str(&["convert"])).is_err());
        assert!(parse_args(&vec_str(&["unknown"])).is_err());
    }

    #[test]
    fn all_five_verify_gates_pass_on_default_micro() {
        let engine = HalfcutEngine::new_random_micro(DEFAULT_MICRO_SEED);
        let gates = verify::run_all_gates(&engine);
        assert_eq!(gates.len(), 5);
        for g in gates {
            assert!(g.passed, "gate {} failed: {}", g.id, g.detail);
        }
    }
}
