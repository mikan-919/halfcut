//! `halfcut` CLI: convert, verify (5 gates), bench (4 categories), dump-micro, build-dict,
//! live daemon lifecycle / hot-reload management (`daemon-status`, `reload-model`, `daemon-stop`),
//! configuration / learning / dictionary / reconversion (`config`, `reset-learning`, `import-dict`,
//! `export-dict`, `reconvert`), and `self-update`.

#![forbid(unsafe_code)]

mod bench;
mod metrics;
mod verify;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use halfcut_engine::{ConvertOptions, HalfcutEngine};
use halfcut_ime::ImeSession;
use halfcut_ime::lattice::{MozcLatticeDict, discover_default_dict_path};
use halfcut_ipc::{
    IpcClient, IpcRequest, IpcResponse, MAX_FRAME_LEN, WireImeConfig, WireInputMethod,
    WireKeymapPreset, WirePunctuationStyle, WireSpaceWidth, default_endpoint,
};

const DEFAULT_MICRO_SEED: u64 = 0x4841_4c46_4355_5431; // "HALFCUT1"
const CLI_CLIENT_ID: u64 = 0x4843_4c49_0000_0001; // "HCLI\0\0\0\x01"

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ConfigPatch {
    live_conversion: Option<bool>,
    auto_jpen: Option<bool>,
    prediction_enabled: Option<bool>,
    special_convert_enabled: Option<bool>,
    incognito_mode: Option<bool>,
    initial_ime_enabled: Option<bool>,
    ctrl_double_tap_teach: Option<bool>,
    input_method: Option<WireInputMethod>,
    keymap_preset: Option<WireKeymapPreset>,
    punctuation_style: Option<WirePunctuationStyle>,
    space_width: Option<WireSpaceWidth>,
    show_annotations: Option<bool>,
    candidates_per_page: Option<u8>,
}

impl ConfigPatch {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn apply_to(&self, cfg: &mut WireImeConfig) {
        if let Some(v) = self.live_conversion {
            cfg.live_conversion = v;
        }
        if let Some(v) = self.auto_jpen {
            cfg.auto_jpen = v;
        }
        if let Some(v) = self.prediction_enabled {
            cfg.prediction_enabled = v;
        }
        if let Some(v) = self.special_convert_enabled {
            cfg.special_convert_enabled = v;
        }
        if let Some(v) = self.incognito_mode {
            cfg.incognito_mode = v;
        }
        if let Some(v) = self.initial_ime_enabled {
            cfg.initial_ime_enabled = v;
        }
        if let Some(v) = self.ctrl_double_tap_teach {
            cfg.ctrl_double_tap_teach = v;
        }
        if let Some(v) = self.input_method {
            cfg.input_method = v;
        }
        if let Some(v) = self.keymap_preset {
            cfg.keymap_preset = v;
        }
        if let Some(v) = self.punctuation_style {
            cfg.punctuation_style = v;
        }
        if let Some(v) = self.space_width {
            cfg.space_width = v;
        }
        if let Some(v) = self.show_annotations {
            cfg.show_annotations = v;
        }
        if let Some(v) = self.candidates_per_page {
            cfg.candidates_per_page = v.clamp(1, 20);
        }
    }
}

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
    Config {
        daemon: Option<String>,
        patch: ConfigPatch,
    },
    ResetLearning {
        daemon: Option<String>,
    },
    ImportDict {
        daemon: Option<String>,
        file: String,
    },
    ExportDict {
        daemon: Option<String>,
        format: String,
    },
    Reconvert {
        daemon: Option<String>,
        surface: String,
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
  halfcut convert        [--model <path.hcpt>] [--daemon <endpoint>] [--top-k 4] [--commit] <raw_keys...>
  halfcut verify         [--model <path.hcpt>]
  halfcut bench          [--model <path.hcpt>] [--iters 20]
  halfcut dump-micro     <out.hcpt>
  halfcut build-dict     --mozc-dir <dictionary_oss_dir> [--scowl-dir <scowl_final_dir>] [--out models/halfcut_mozc.hcdict]
  halfcut daemon-status  [--daemon <endpoint>]
  halfcut reload-model   [--daemon <endpoint>] [--model <path.hcpt>]
  halfcut daemon-stop    [--daemon <endpoint>]
  halfcut config         [--daemon <endpoint>] [--incognito on|off] [--prediction on|off]
                         [--special-convert on|off] [--live-conversion on|off] [--auto-jpen on|off]
                         [--annotations on|off] [--ctrl-double-tap-teach on|off]
                         [--input-method romaji|jiskana] [--keymap halfcut|msime|google|atok]
                         [--punctuation touten|comma|touten-period|comma-kuten]
                         [--space-width context|half|full] [--initial-mode jp|ascii]
                         [--candidates-per-page 1..20]
  halfcut reset-learning [--daemon <endpoint>]
  halfcut import-dict    [--daemon <endpoint>] <file>
  halfcut export-dict    [--daemon <endpoint>] [--format mozc|msime|halfcut]
  halfcut reconvert      [--daemon <endpoint>] <surface>
  halfcut self-update    [--check] [--tag <latest|vX.Y.Z>] [--repo mikan-919/halfcut]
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
        "config" => parse_config(&args[1..]),
        "reset-learning" => parse_daemon_only("reset-learning", &args[1..])
            .map(|daemon| Command::ResetLearning { daemon }),
        "import-dict" => parse_import_dict(&args[1..]),
        "export-dict" => parse_export_dict(&args[1..]),
        "reconvert" => parse_reconvert(&args[1..]),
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

fn parse_toggle(flag: &str, raw: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" => Ok(true),
        "off" | "false" | "0" => Ok(false),
        _ => Err(format!("invalid {flag} value '{raw}' (expected on|off)")),
    }
}

fn parse_initial_mode(raw: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "jp" | "japanese" | "hiragana" | "on" | "true" => Ok(true),
        "ascii" | "en" | "english" | "off" | "false" => Ok(false),
        _ => Err(format!(
            "invalid --initial-mode value '{raw}' (expected jp|ascii)"
        )),
    }
}

fn parse_input_method(raw: &str) -> Result<WireInputMethod, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "romaji" | "roman" => Ok(WireInputMethod::Romaji),
        "jiskana" | "jis_kana" | "jis-kana" | "kana" => Ok(WireInputMethod::JisKana),
        _ => Err(format!(
            "invalid --input-method value '{raw}' (expected romaji|jiskana)"
        )),
    }
}

fn parse_keymap_preset(raw: &str) -> Result<WireKeymapPreset, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "halfcut" => Ok(WireKeymapPreset::Halfcut),
        "msime" | "ms_ime" | "ms-ime" => Ok(WireKeymapPreset::MsIme),
        "google" | "mozc" => Ok(WireKeymapPreset::Google),
        "atok" => Ok(WireKeymapPreset::Atok),
        _ => Err(format!(
            "invalid --keymap value '{raw}' (expected halfcut|msime|google|atok)"
        )),
    }
}

fn parse_punctuation_style(raw: &str) -> Result<WirePunctuationStyle, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "touten" | "touten-kuten" | "touten_kuten" | "toutenkuten" => {
            Ok(WirePunctuationStyle::ToutenKuten)
        }
        "comma" | "comma-period" | "comma_period" | "commaperiod" => {
            Ok(WirePunctuationStyle::CommaPeriod)
        }
        "touten-period" | "touten_period" | "toutenperiod" => {
            Ok(WirePunctuationStyle::ToutenPeriod)
        }
        "comma-kuten" | "comma_kuten" | "commakuten" => Ok(WirePunctuationStyle::CommaKuten),
        _ => Err(format!(
            "invalid --punctuation value '{raw}' (expected touten|comma|touten-period|comma-kuten)"
        )),
    }
}

fn parse_space_width(raw: &str) -> Result<WireSpaceWidth, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "context" | "auto" => Ok(WireSpaceWidth::Context),
        "half" | "halfwidth" | "ascii" => Ok(WireSpaceWidth::Half),
        "full" | "fullwidth" | "zenkaku" => Ok(WireSpaceWidth::Full),
        _ => Err(format!(
            "invalid --space-width value '{raw}' (expected context|half|full)"
        )),
    }
}

fn parse_export_format(raw: &str) -> Result<String, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "mozc" | "google" => Ok("mozc".to_string()),
        "msime" | "ms-ime" | "ime" => Ok("msime".to_string()),
        "halfcut" | "tsv" => Ok("halfcut".to_string()),
        _ => Err(format!(
            "invalid --format value '{raw}' (expected mozc|msime|halfcut)"
        )),
    }
}

fn parse_config(args: &[String]) -> Result<Command, String> {
    let mut daemon = None;
    let mut patch = ConfigPatch::default();
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let next_val = |idx: &mut usize, name: &str| -> Result<&str, String> {
            *idx += 1;
            args.get(*idx)
                .map(String::as_str)
                .ok_or_else(|| format!("{name} requires a value"))
        };
        match flag {
            "--daemon" => {
                daemon = Some(next_val(&mut i, "--daemon")?.to_string());
            }
            "--incognito" => {
                patch.incognito_mode = Some(parse_toggle(flag, next_val(&mut i, flag)?)?);
            }
            "--prediction" => {
                patch.prediction_enabled = Some(parse_toggle(flag, next_val(&mut i, flag)?)?);
            }
            "--special-convert" => {
                patch.special_convert_enabled = Some(parse_toggle(flag, next_val(&mut i, flag)?)?);
            }
            "--live-conversion" => {
                patch.live_conversion = Some(parse_toggle(flag, next_val(&mut i, flag)?)?);
            }
            "--auto-jpen" => {
                patch.auto_jpen = Some(parse_toggle(flag, next_val(&mut i, flag)?)?);
            }
            "--annotations" => {
                patch.show_annotations = Some(parse_toggle(flag, next_val(&mut i, flag)?)?);
            }
            "--ctrl-double-tap-teach" => {
                patch.ctrl_double_tap_teach = Some(parse_toggle(flag, next_val(&mut i, flag)?)?);
            }
            "--input-method" => {
                patch.input_method = Some(parse_input_method(next_val(&mut i, flag)?)?);
            }
            "--keymap" => {
                patch.keymap_preset = Some(parse_keymap_preset(next_val(&mut i, flag)?)?);
            }
            "--punctuation" => {
                patch.punctuation_style = Some(parse_punctuation_style(next_val(&mut i, flag)?)?);
            }
            "--space-width" => {
                patch.space_width = Some(parse_space_width(next_val(&mut i, flag)?)?);
            }
            "--initial-mode" => {
                patch.initial_ime_enabled = Some(parse_initial_mode(next_val(&mut i, flag)?)?);
            }
            "--candidates-per-page" => {
                let raw = next_val(&mut i, flag)?;
                let n = raw
                    .parse::<u8>()
                    .map_err(|_| format!("invalid {flag} value '{raw}' (expected 1..=20)"))?;
                if !(1..=20).contains(&n) {
                    return Err(format!("{flag} must be between 1 and 20 (got {n})"));
                }
                patch.candidates_per_page = Some(n);
            }
            other => return Err(format!("unknown argument for config: {other}")),
        }
        i += 1;
    }
    Ok(Command::Config { daemon, patch })
}

fn parse_import_dict(args: &[String]) -> Result<Command, String> {
    let mut daemon = None;
    let mut file = None;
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
            "--" => {
                i += 1;
                if let Some(rest) = args.get(i) {
                    if file.is_some() || i + 1 < args.len() {
                        return Err("import-dict accepts exactly one <file> argument".to_string());
                    }
                    file = Some(rest.clone());
                }
                break;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown argument for import-dict: {flag}"));
            }
            path => {
                if file.is_some() {
                    return Err("import-dict accepts exactly one <file> argument".to_string());
                }
                file = Some(path.to_string());
            }
        }
        i += 1;
    }
    let file = file.ok_or_else(|| "import-dict requires a <file> argument".to_string())?;
    Ok(Command::ImportDict { daemon, file })
}

fn parse_export_dict(args: &[String]) -> Result<Command, String> {
    let mut daemon = None;
    let mut format = "halfcut".to_string();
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
            "--format" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or_else(|| "--format requires mozc|msime|halfcut".to_string())?;
                format = parse_export_format(raw)?;
            }
            other => return Err(format!("unknown argument for export-dict: {other}")),
        }
        i += 1;
    }
    Ok(Command::ExportDict { daemon, format })
}

fn parse_reconvert(args: &[String]) -> Result<Command, String> {
    let mut daemon = None;
    let mut surface = None;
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
            "--" => {
                i += 1;
                if let Some(rest) = args.get(i) {
                    if surface.is_some() || i + 1 < args.len() {
                        return Err("reconvert accepts exactly one <surface> argument".to_string());
                    }
                    surface = Some(rest.clone());
                }
                break;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown argument for reconvert: {flag}"));
            }
            text => {
                if surface.is_some() {
                    return Err("reconvert accepts exactly one <surface> argument".to_string());
                }
                surface = Some(text.to_string());
            }
        }
        i += 1;
    }
    let surface = surface.ok_or_else(|| "reconvert requires a <surface> argument".to_string())?;
    Ok(Command::Reconvert { daemon, surface })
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
    let dict = discover_default_dict_path().and_then(|p| match MozcLatticeDict::load_from_file(&p) {
        Ok(d) => Some(Arc::new(d)),
        Err(e) => {
            eprintln!("warning: failed to load dictionary '{}': {e}", p.display());
            None
        }
    });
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

fn connect_daemon(daemon: Option<&str>) -> Result<(String, IpcClient), String> {
    let endpoint = daemon.map(str::to_owned).unwrap_or_else(default_endpoint);
    let client = IpcClient::connect(&endpoint)
        .map_err(|e| format!("halfcutd is not reachable at {endpoint}: {e}"))?;
    Ok((endpoint, client))
}

fn format_bool(v: bool) -> &'static str {
    if v { "on" } else { "off" }
}

fn format_input_method(v: WireInputMethod) -> &'static str {
    match v {
        WireInputMethod::Romaji => "romaji",
        WireInputMethod::JisKana => "jiskana",
    }
}

fn format_keymap_preset(v: WireKeymapPreset) -> &'static str {
    match v {
        WireKeymapPreset::Halfcut => "halfcut",
        WireKeymapPreset::MsIme => "msime",
        WireKeymapPreset::Google => "google",
        WireKeymapPreset::Atok => "atok",
    }
}

fn format_punctuation_style(v: WirePunctuationStyle) -> &'static str {
    match v {
        WirePunctuationStyle::ToutenKuten => "touten",
        WirePunctuationStyle::CommaPeriod => "comma",
        WirePunctuationStyle::ToutenPeriod => "touten-period",
        WirePunctuationStyle::CommaKuten => "comma-kuten",
    }
}

fn format_space_width(v: WireSpaceWidth) -> &'static str {
    match v {
        WireSpaceWidth::Context => "context",
        WireSpaceWidth::Half => "half",
        WireSpaceWidth::Full => "full",
    }
}

fn print_config(endpoint: &str, cfg: &WireImeConfig) {
    println!("halfcutd config ({endpoint}):");
    println!(
        "  live_conversion:       {}",
        format_bool(cfg.live_conversion)
    );
    println!("  auto_jpen:             {}", format_bool(cfg.auto_jpen));
    println!(
        "  prediction:            {}",
        format_bool(cfg.prediction_enabled)
    );
    println!(
        "  special_convert:       {}",
        format_bool(cfg.special_convert_enabled)
    );
    println!(
        "  incognito:             {}",
        format_bool(cfg.incognito_mode)
    );
    println!(
        "  initial_mode:          {}",
        if cfg.initial_ime_enabled {
            "jp"
        } else {
            "ascii"
        }
    );
    println!(
        "  ctrl_double_tap_teach: {}",
        format_bool(cfg.ctrl_double_tap_teach)
    );
    println!(
        "  input_method:          {}",
        format_input_method(cfg.input_method)
    );
    println!(
        "  keymap:                {}",
        format_keymap_preset(cfg.keymap_preset)
    );
    println!(
        "  punctuation:           {}",
        format_punctuation_style(cfg.punctuation_style)
    );
    println!(
        "  space_width:           {}",
        format_space_width(cfg.space_width)
    );
    println!(
        "  annotations:           {}",
        format_bool(cfg.show_annotations)
    );
    println!("  candidates_per_page:   {}", cfg.candidates_per_page);
    if cfg.excluded_apps.is_empty() {
        println!("  excluded_apps:         (none)");
    } else {
        println!("  excluded_apps:         {}", cfg.excluded_apps.join(", "));
    }
}

fn run_daemon_status(daemon: Option<&str>) -> Result<(), String> {
    let (endpoint, mut client) = connect_daemon(daemon)?;
    let resp = client.call(&IpcRequest::GetDaemonInfo)?;
    print_daemon_info(&endpoint, resp)
}

fn run_reload_model(daemon: Option<&str>, model: Option<&str>) -> Result<(), String> {
    let (endpoint, mut client) = connect_daemon(daemon)?;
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

fn run_config(daemon: Option<&str>, patch: &ConfigPatch) -> Result<(), String> {
    let (endpoint, mut client) = connect_daemon(daemon)?;
    let mut cfg = match client.call(&IpcRequest::GetConfig)? {
        IpcResponse::Config(c) => c,
        IpcResponse::Error(msg) => return Err(format!("daemon error: {msg}")),
        other => return Err(format!("unexpected config response: {other:?}")),
    };

    if patch.is_empty() {
        print_config(&endpoint, &cfg);
        return Ok(());
    }

    patch.apply_to(&mut cfg);
    match client.call(&IpcRequest::SetConfig(cfg.clone()))? {
        IpcResponse::Ack => {
            print_config(&endpoint, &cfg);
            Ok(())
        }
        IpcResponse::Config(updated) => {
            print_config(&endpoint, &updated);
            Ok(())
        }
        IpcResponse::Error(msg) => Err(format!("daemon config update error: {msg}")),
        other => Err(format!("unexpected set-config response: {other:?}")),
    }
}

fn run_reset_learning(daemon: Option<&str>) -> Result<(), String> {
    let (endpoint, mut client) = connect_daemon(daemon)?;
    match client.call(&IpcRequest::ResetLearning)? {
        IpcResponse::Ack => {
            println!("learning data reset ({endpoint})");
            Ok(())
        }
        IpcResponse::Error(msg) => Err(format!("daemon error: {msg}")),
        other => Err(format!("unexpected reset-learning response: {other:?}")),
    }
}

fn run_import_dict(daemon: Option<&str>, file: &str) -> Result<(), String> {
    let content =
        fs::read_to_string(file).map_err(|e| format!("failed to read '{file}': {e}"))?;
    let max_payload = MAX_FRAME_LEN.saturating_sub(16);
    if content.len() > max_payload {
        return Err(format!(
            "dictionary file '{file}' is too large for a single IPC frame ({} bytes > {max_payload} bytes)",
            content.len()
        ));
    }
    let (endpoint, mut client) = connect_daemon(daemon)?;
    match client.call(&IpcRequest::ImportUserLexicon { content })? {
        IpcResponse::ImportedCount(count) => {
            println!("imported {count} entries from {file} ({endpoint})");
            Ok(())
        }
        IpcResponse::Error(msg) => Err(format!("daemon error: {msg}")),
        other => Err(format!("unexpected import-dict response: {other:?}")),
    }
}

fn run_export_dict(daemon: Option<&str>, format: &str) -> Result<(), String> {
    let (_endpoint, mut client) = connect_daemon(daemon)?;
    match client.call(&IpcRequest::ExportUserLexicon {
        format: format.to_string(),
    })? {
        IpcResponse::ExportedText(text) => {
            print!("{text}");
            Ok(())
        }
        IpcResponse::Error(msg) => Err(format!("daemon error: {msg}")),
        other => Err(format!("unexpected export-dict response: {other:?}")),
    }
}

fn run_reconvert(daemon: Option<&str>, surface: &str) -> Result<(), String> {
    let (endpoint, mut client) = connect_daemon(daemon)?;
    match client.call(&IpcRequest::Reconvert {
        client_id: CLI_CLIENT_ID,
        surface: surface.to_string(),
    })? {
        IpcResponse::KeyOutcome { view, .. } => {
            if !view.raw_preedit.is_empty() {
                println!(
                    "reconvert: {surface} (reading={}, daemon={endpoint})",
                    view.raw_preedit
                );
            } else {
                println!("reconvert: {surface} (daemon={endpoint})");
            }
            if view.candidates.is_empty() {
                println!("  (no candidates found)");
            } else {
                for (idx, cand) in view.candidates.iter().enumerate() {
                    let note = view
                        .candidate_annotations
                        .get(idx)
                        .map(String::as_str)
                        .unwrap_or("");
                    if note.is_empty() {
                        println!("  [{}] {cand}", idx + 1);
                    } else {
                        println!("  [{}] {cand}  ({note})", idx + 1);
                    }
                }
            }
            Ok(())
        }
        IpcResponse::Candidates(cands) => {
            println!("reconvert: {surface} (daemon={endpoint})");
            if cands.is_empty() {
                println!("  (no candidates found)");
            } else {
                for (idx, cand) in cands.iter().enumerate() {
                    println!("  [{}] {cand}", idx + 1);
                }
            }
            Ok(())
        }
        IpcResponse::Error(msg) => Err(format!("daemon error: {msg}")),
        other => Err(format!("unexpected reconvert response: {other:?}")),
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
        println!("halfcut self-update is automated via update.ps1 on Windows.");
        if check_only {
            println!("On Linux, check for updates with:");
            println!("  git fetch && git status");
            println!("  https://github.com/{repo}/releases/tag/{tag}");
        }
        println!("To update Halfcut on Linux, run from your repository clone:");
        println!("  git pull");
        println!("  ./packaging/linux/install-linux.sh");
        Ok(())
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
        Command::Config { daemon, patch } => run_config(daemon.as_deref(), &patch).map(|()| true),
        Command::ResetLearning { daemon } => run_reset_learning(daemon.as_deref()).map(|()| true),
        Command::ImportDict { daemon, file } => {
            run_import_dict(daemon.as_deref(), &file).map(|()| true)
        }
        Command::ExportDict { daemon, format } => {
            run_export_dict(daemon.as_deref(), &format).map(|()| true)
        }
        Command::Reconvert { daemon, surface } => {
            run_reconvert(daemon.as_deref(), &surface).map(|()| true)
        }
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
    fn cli_arg_parsing_covers_v0120_subcommands() {
        assert_eq!(
            parse_args(&vec_str(&["config"])),
            Ok(Command::Config {
                daemon: None,
                patch: ConfigPatch::default(),
            })
        );
        assert_eq!(
            parse_args(&vec_str(&[
                "config",
                "--daemon",
                "unix:///tmp/hc.sock",
                "--incognito",
                "on",
                "--prediction",
                "off",
                "--special-convert",
                "on",
                "--live-conversion",
                "off",
                "--auto-jpen",
                "on",
                "--annotations",
                "off",
                "--ctrl-double-tap-teach",
                "off",
                "--input-method",
                "jiskana",
                "--keymap",
                "google",
                "--punctuation",
                "comma-kuten",
                "--space-width",
                "full",
                "--initial-mode",
                "ascii",
                "--candidates-per-page",
                "7",
            ])),
            Ok(Command::Config {
                daemon: Some("unix:///tmp/hc.sock".to_string()),
                patch: ConfigPatch {
                    live_conversion: Some(false),
                    auto_jpen: Some(true),
                    prediction_enabled: Some(false),
                    special_convert_enabled: Some(true),
                    incognito_mode: Some(true),
                    initial_ime_enabled: Some(false),
                    ctrl_double_tap_teach: Some(false),
                    input_method: Some(WireInputMethod::JisKana),
                    keymap_preset: Some(WireKeymapPreset::Google),
                    punctuation_style: Some(WirePunctuationStyle::CommaKuten),
                    space_width: Some(WireSpaceWidth::Full),
                    show_annotations: Some(false),
                    candidates_per_page: Some(7),
                },
            })
        );
        assert!(parse_args(&vec_str(&["config", "--incognito", "maybe"])).is_err());
        assert!(parse_args(&vec_str(&["config", "--input-method", "dvorak"])).is_err());
        assert!(parse_args(&vec_str(&["config", "--keymap", "vim"])).is_err());
        assert!(parse_args(&vec_str(&["config", "--punctuation", "bang"])).is_err());
        assert!(parse_args(&vec_str(&["config", "--initial-mode", "klingon"])).is_err());
        assert!(parse_args(&vec_str(&["config", "--candidates-per-page", "0"])).is_err());
        assert!(parse_args(&vec_str(&["config", "--candidates-per-page", "21"])).is_err());

        assert_eq!(
            parse_args(&vec_str(&["reset-learning"])),
            Ok(Command::ResetLearning { daemon: None })
        );
        assert_eq!(
            parse_args(&vec_str(&["reset-learning", "--daemon", "127.0.0.1:41919"])),
            Ok(Command::ResetLearning {
                daemon: Some("127.0.0.1:41919".to_string()),
            })
        );

        assert_eq!(
            parse_args(&vec_str(&["import-dict", "words.tsv"])),
            Ok(Command::ImportDict {
                daemon: None,
                file: "words.tsv".to_string(),
            })
        );
        assert_eq!(
            parse_args(&vec_str(&["import-dict", "--daemon", "unix:///a.sock", "--", "-words.tsv"])),
            Ok(Command::ImportDict {
                daemon: Some("unix:///a.sock".to_string()),
                file: "-words.tsv".to_string(),
            })
        );
        assert!(parse_args(&vec_str(&["import-dict"])).is_err());
        assert!(parse_args(&vec_str(&["import-dict", "a.tsv", "b.tsv"])).is_err());

        assert_eq!(
            parse_args(&vec_str(&["export-dict"])),
            Ok(Command::ExportDict {
                daemon: None,
                format: "halfcut".to_string(),
            })
        );
        assert_eq!(
            parse_args(&vec_str(&["export-dict", "--format", "mozc"])),
            Ok(Command::ExportDict {
                daemon: None,
                format: "mozc".to_string(),
            })
        );
        assert_eq!(
            parse_args(&vec_str(&["export-dict", "--format", "msime"])),
            Ok(Command::ExportDict {
                daemon: None,
                format: "msime".to_string(),
            })
        );
        assert!(parse_args(&vec_str(&["export-dict", "--format", "xml"])).is_err());

        assert_eq!(
            parse_args(&vec_str(&["reconvert", "東京"])),
            Ok(Command::Reconvert {
                daemon: None,
                surface: "東京".to_string(),
            })
        );
        assert_eq!(
            parse_args(&vec_str(&["reconvert", "--daemon", "unix:///a.sock", "--", "-東京"])),
            Ok(Command::Reconvert {
                daemon: Some("unix:///a.sock".to_string()),
                surface: "-東京".to_string(),
            })
        );
        assert!(parse_args(&vec_str(&["reconvert"])).is_err());
    }

    #[test]
    fn config_patch_applies_only_specified_fields() {
        let mut cfg = WireImeConfig::default();
        let patch = ConfigPatch {
            incognito_mode: Some(true),
            punctuation_style: Some(WirePunctuationStyle::ToutenPeriod),
            ..ConfigPatch::default()
        };
        assert!(!patch.is_empty());
        patch.apply_to(&mut cfg);
        assert!(cfg.incognito_mode);
        assert_eq!(cfg.punctuation_style, WirePunctuationStyle::ToutenPeriod);
        assert!(cfg.live_conversion);
        assert!(cfg.prediction_enabled);
        assert_eq!(cfg.keymap_preset, WireKeymapPreset::Halfcut);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn self_update_succeeds_with_instructions_on_non_windows() {
        assert!(run_self_update(false, "latest", "mikan-919/halfcut").is_ok());
        assert!(run_self_update(true, "v0.1.20", "mikan-919/halfcut").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn ipc_v0120_subcommands_roundtrip_over_unix_socket() {
        use halfcut_ipc::{
            WireImeView, decode_request, encode_response, read_frame, write_frame,
        };
        use std::os::unix::net::UnixListener;
        use std::thread;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let sock_path = std::path::PathBuf::from(format!(
            "/tmp/hc-cli-{}-{}.sock",
            std::process::id(),
            nanos % 1_000_000_000
        ));
        let dict_path = std::path::PathBuf::from(format!(
            "/tmp/hc-cli-dict-{}-{}.tsv",
            std::process::id(),
            nanos % 1_000_000_000
        ));
        let _ = fs::remove_file(&sock_path);
        fs::write(&dict_path, "はーふかっと\tHalfcut\t固有名詞\n").expect("write temp dict");

        let listener = UnixListener::bind(&sock_path).expect("bind unix socket");
        let server = thread::spawn(move || {
            let accept_and_read = |listener: &UnixListener| {
                let (mut stream, _) = listener.accept().expect("accept");
                loop {
                    let req = decode_request(&read_frame(&mut stream).unwrap()).unwrap();
                    if matches!(req, IpcRequest::Authenticate { .. }) {
                        write_frame(&mut stream, &encode_response(&IpcResponse::Ack)).unwrap();
                        continue;
                    }
                    return (stream, req);
                }
            };

            // 1. config GET
            let (mut s, req) = accept_and_read(&listener);
            assert_eq!(req, IpcRequest::GetConfig);
            write_frame(
                &mut s,
                &encode_response(&IpcResponse::Config(WireImeConfig::default())),
            )
            .unwrap();
            // 2. config SET (same connection)
            let req2 = decode_request(&read_frame(&mut s).unwrap()).unwrap();
            match req2 {
                IpcRequest::SetConfig(cfg) => {
                    assert!(cfg.incognito_mode);
                    assert_eq!(cfg.keymap_preset, WireKeymapPreset::Atok);
                }
                other => panic!("expected SetConfig, got {other:?}"),
            }
            write_frame(&mut s, &encode_response(&IpcResponse::Ack)).unwrap();

            // 3. reset-learning
            let (mut s, req) = accept_and_read(&listener);
            assert_eq!(req, IpcRequest::ResetLearning);
            write_frame(&mut s, &encode_response(&IpcResponse::Ack)).unwrap();

            // 4. import-dict
            let (mut s, req) = accept_and_read(&listener);
            match req {
                IpcRequest::ImportUserLexicon { content } => {
                    assert!(content.contains("Halfcut"));
                }
                other => panic!("expected ImportUserLexicon, got {other:?}"),
            }
            write_frame(&mut s, &encode_response(&IpcResponse::ImportedCount(1))).unwrap();

            // 5. export-dict
            let (mut s, req) = accept_and_read(&listener);
            assert_eq!(
                req,
                IpcRequest::ExportUserLexicon {
                    format: "mozc".to_string()
                }
            );
            write_frame(
                &mut s,
                &encode_response(&IpcResponse::ExportedText(
                    "はーふかっと\tHalfcut\t固有名詞\t\n".to_string(),
                )),
            )
            .unwrap();

            // 6. reconvert
            let (mut s, req) = accept_and_read(&listener);
            assert_eq!(
                req,
                IpcRequest::Reconvert {
                    client_id: CLI_CLIENT_ID,
                    surface: "東京".to_string(),
                }
            );
            write_frame(
                &mut s,
                &encode_response(&IpcResponse::KeyOutcome {
                    pass_through: false,
                    committed: None,
                    view: WireImeView {
                        composing: true,
                        selecting: true,
                        raw_preedit: "とうきょう".to_string(),
                        candidates: vec!["凍京".to_string(), "東京".to_string()],
                        candidate_annotations: vec![String::new(), "地名".to_string()],
                        ..WireImeView::default()
                    },
                }),
            )
            .unwrap();
        });

        let ep = format!("unix://{}", sock_path.display());
        let patch = ConfigPatch {
            incognito_mode: Some(true),
            keymap_preset: Some(WireKeymapPreset::Atok),
            ..ConfigPatch::default()
        };
        run_config(Some(&ep), &patch).expect("run_config");
        run_reset_learning(Some(&ep)).expect("run_reset_learning");
        run_import_dict(Some(&ep), &dict_path.display().to_string()).expect("run_import_dict");
        run_export_dict(Some(&ep), "mozc").expect("run_export_dict");
        run_reconvert(Some(&ep), "東京").expect("run_reconvert");

        server.join().expect("server thread");
        let _ = fs::remove_file(&sock_path);
        let _ = fs::remove_file(&dict_path);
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
