#![forbid(unsafe_code)]

pub mod tray_assets;

use std::collections::{HashMap, VecDeque};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use halfcut_engine::HalfcutEngine;
use halfcut_format::ZbtSessionDelta;
use halfcut_ime::lattice::{MozcLatticeDict, discover_default_dict_path};
use halfcut_ime::{
    ClientSessionSnapshot, CustomRomajiTable, ForcedInputMode as ImeForcedInputMode, ImeConfig,
    ImeOutcome, ImePhase, ImeSession, ImeView, InputMethod, KeyInput, KeymapPreset,
    PunctuationStyle, SpaceWidth, UserHistory, UserLexEntry, UserLexicon, UserPos,
};
#[cfg(windows)]
use halfcut_ipc::{WinNamedPipeListener, WinNamedPipeStream};
use halfcut_ipc::{
    ForcedInputMode as WireForcedInputMode, IpcRequest, IpcResponse, WireImeConfig, WireImeView,
    WireInputMethod, WireKey, WireKeymapPreset, WirePunctuationStyle, WireSegment,
    WireSpaceWidth, WireUserLexEntry, WireUserPos, decode_request, encode_response, read_frame,
    verify_auth_token, write_frame,
};
use tray_assets::TrayStatusSummary;

/// Maximum number of concurrent IPC client connections accepted by the daemon.
pub const MAX_CONCURRENT_CONNS: usize = 64;

/// Maximum number of per-client session snapshots retained in memory (LRU evicted).
pub const MAX_CLIENT_SNAPSHOTS: usize = 64;

/// Per-connection read/write timeout to prevent stalled clients from pinning worker threads.
const IPC_IO_TIMEOUT: Duration = Duration::from_secs(15);

/// Automatic background persistence thresholds.
const AUTO_FLUSH_COMMITS: u64 = 16;
const AUTO_FLUSH_INTERVAL: Duration = Duration::from_secs(30);

type ShutdownHook = Arc<Mutex<Option<Box<dyn Fn() + Send + 'static>>>>;

pub struct DaemonConfig {
    pub endpoint: String,
    pub auto_save_delta: Option<PathBuf>,
    pub auth_token: Option<[u8; 32]>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            endpoint: halfcut_ipc::default_endpoint(),
            auto_save_delta: None,
            auth_token: default_auth_token(),
        }
    }
}

/// Loads or creates the user-scoped 32-byte IPC authentication token.
pub fn default_auth_token() -> Option<[u8; 32]> {
    match halfcut_ipc::load_or_create_auth_token() {
        Ok(tok) => Some(tok),
        Err(err) => {
            eprintln!("halfcutd: warning: failed to load or create IPC auth token: {err}");
            None
        }
    }
}

/// Discovers the default `.hcpt` checkpoint across `HALFCUT_MODEL`, CWD `models/`,
/// executable ancestor directories, `%LOCALAPPDATA%\halfcut\models`, and `%ProgramFiles%\halfcut\models`.
pub fn discover_default_model_path() -> Option<PathBuf> {
    if let Ok(env_path) = std::env::var("HALFCUT_MODEL")
        && !env_path.trim().is_empty()
    {
        let p = PathBuf::from(env_path);
        if p.is_file() {
            return Some(p);
        }
    }

    let model_names = ["galois_03a_mini8m_i8.hcpt", "galois_03a_mini8m_bf16.hcpt"];

    for name in model_names {
        let p = PathBuf::from("models").join(name);
        if p.is_file() {
            return Some(p);
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(4) {
            for name in model_names {
                let p = ancestor.join("models").join(name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }

    for env_key in ["LOCALAPPDATA", "ProgramFiles"] {
        if let Some(base) = std::env::var_os(env_key)
            && !base.is_empty()
        {
            let models_dir = PathBuf::from(base).join("halfcut").join("models");
            for name in model_names {
                let p = models_dir.join(name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }

    None
}

/// Computes the standard per-user `user_zbt.hczbt` delta file path on Windows and Unix.
pub fn default_user_delta_path() -> Option<PathBuf> {
    if let Some(local_app) = std::env::var_os("LOCALAPPDATA")
        && !local_app.is_empty()
    {
        return Some(
            PathBuf::from(local_app)
                .join("halfcut")
                .join("user_zbt.hczbt"),
        );
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME")
        && !xdg.is_empty()
    {
        return Some(PathBuf::from(xdg).join("halfcut").join("user_zbt.hczbt"));
    }
    if let Some(home) = std::env::var_os("HOME")
        && !home.is_empty()
    {
        return Some(
            PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("halfcut")
                .join("user_zbt.hczbt"),
        );
    }
    None
}

fn try_load_default_dict() -> Option<Arc<MozcLatticeDict>> {
    let path = discover_default_dict_path()?;
    match MozcLatticeDict::load_from_file(&path) {
        Ok(d) => {
            eprintln!(
                "halfcutd loaded Mozc lattice dictionary {} ({} entries, {} readings)",
                path.display(),
                d.num_entries(),
                d.num_buckets()
            );
            Some(Arc::new(d))
        }
        Err(err) => {
            eprintln!(
                "halfcutd: warning: failed to load dictionary {}: {err}",
                path.display()
            );
            None
        }
    }
}

fn load_persisted_user_data(session: &mut ImeSession, delta_path: &Path) {
    // Load ZBT delta with `.bak` recovery and `.corrupt` quarantine so a corrupted file
    // never prevents daemon startup. Skip if caller already loaded delta state into `engine`.
    let st = session.engine().stats();
    if st.zbt_updates == 0 && st.committed_clauses == 0 {
        match ZbtSessionDelta::load_from_file_or_backup(delta_path) {
            Ok(Some(delta)) => {
                if let Err(err) = session.engine_mut().import_zbt_delta(&delta) {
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

    let Some(data_dir) = delta_path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return;
    };

    let lex_path = data_dir.join("user_lexicon.tsv");
    if lex_path.is_file() {
        match UserLexicon::load_from_file(&lex_path) {
            Ok(lex) => session.set_user_lexicon(lex),
            Err(err) => eprintln!(
                "halfcutd: warning: failed to load user lexicon {}: {err}",
                lex_path.display()
            ),
        }
    }

    let hist_path = data_dir.join("user_history.tsv");
    if hist_path.is_file() {
        match UserHistory::load_from_file(&hist_path) {
            Ok(hist) => session.set_user_history(hist),
            Err(err) => eprintln!(
                "halfcutd: warning: failed to load user history {}: {err}",
                hist_path.display()
            ),
        }
    }

    let cfg_path = data_dir.join("config.toml");
    if cfg_path.is_file() {
        match ImeConfig::load_from_file(&cfg_path) {
            Ok(cfg) => session.set_config(cfg),
            Err(err) => eprintln!(
                "halfcutd: warning: failed to load config {}: {err}",
                cfg_path.display()
            ),
        }
    }

    let romaji_path = data_dir.join("romaji_table.tsv");
    if romaji_path.is_file() {
        match CustomRomajiTable::load_from_file(&romaji_path) {
            Ok(table) => session.set_custom_romaji(table),
            Err(err) => eprintln!(
                "halfcutd: warning: failed to load custom romaji table {}: {err}",
                romaji_path.display()
            ),
        }
    }
}

fn validate_model_path(path: &Path) -> Result<(), String> {
    let raw = path.to_string_lossy();
    if raw.trim().is_empty() {
        return Err("model path is empty".to_string());
    }
    if raw.contains('\0') {
        return Err("model path contains NUL byte".to_string());
    }
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(format!(
                "model path must not contain '..': {}",
                path.display()
            ));
        }
    }
    let has_hcpt_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("hcpt"));
    if !has_hcpt_ext {
        return Err(format!(
            "model path must have .hcpt extension: {}",
            path.display()
        ));
    }
    if !path.is_file() {
        return Err(format!("model file not found: {}", path.display()));
    }
    Ok(())
}

fn ensure_dir_for_file(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| {
            format!("failed to create directory {}: {e}", parent.display())
        })?;
    }
    Ok(())
}

fn persist_bundle(
    delta_path: &Path,
    delta: &ZbtSessionDelta,
    lexicon: &UserLexicon,
    history: &UserHistory,
) -> Result<(), String> {
    ensure_dir_for_file(delta_path)?;
    let mut first_err: Option<String> = None;

    let lex_path = delta_path.with_file_name("user_lexicon.tsv");
    if let Err(err) = lexicon.save_to_file(&lex_path) {
        let msg = format!("failed to save user lexicon {}: {err}", lex_path.display());
        eprintln!("halfcutd: error: {msg}");
        first_err.get_or_insert(msg);
    }

    let hist_path = delta_path.with_file_name("user_history.tsv");
    if let Err(err) = history.save_to_file(&hist_path) {
        let msg = format!("failed to save user history {}: {err}", hist_path.display());
        eprintln!("halfcutd: error: {msg}");
        first_err.get_or_insert(msg);
    }

    if let Err(err) = delta.save_to_file(delta_path) {
        let msg = format!("failed to save ZBT delta {}: {err}", delta_path.display());
        eprintln!("halfcutd: error: {msg}");
        first_err.get_or_insert(msg);
    }

    match first_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

pub struct DaemonCore {
    session: ImeSession,
    active_client_id: Option<u64>,
    client_snapshots: HashMap<u64, ClientSessionSnapshot>,
    client_lru: VecDeque<u64>,
    last_latency_us: u64,
    auto_save_delta: Option<PathBuf>,
    model_path: String,
    dirty_commits: u64,
    last_flush: Instant,
    lexicon_gen: u64,
}

impl DaemonCore {
    pub fn new(engine: HalfcutEngine, auto_save_delta: Option<PathBuf>) -> Self {
        let dict = try_load_default_dict();
        let mut session = ImeSession::with_dictionary(engine, dict);
        if let Some(ref delta_path) = auto_save_delta {
            load_persisted_user_data(&mut session, delta_path);
        }
        Self {
            session,
            active_client_id: None,
            client_snapshots: HashMap::new(),
            client_lru: VecDeque::new(),
            last_latency_us: 0,
            auto_save_delta,
            model_path: "<in-memory>".to_string(),
            dirty_commits: 0,
            last_flush: Instant::now(),
            lexicon_gen: 0,
        }
    }

    pub fn with_model_path(mut self, model_path: impl Into<String>) -> Self {
        self.model_path = model_path.into();
        self
    }

    pub fn set_tz_offset_secs(&mut self, offset_secs: i32) {
        self.session.set_tz_offset_secs(offset_secs);
    }

    pub fn daemon_info_response(&self) -> IpcResponse {
        let eng = self.session.engine();
        let st = eng.stats();
        let preset = self.effective_preset();
        IpcResponse::DaemonInfo {
            version: env!("CARGO_PKG_VERSION").to_string(),
            model_path: self.model_path.clone(),
            preset,
            step: eng.step(),
            state_bytes: st.state_bytes as u64,
            committed_clauses: st.committed_clauses,
            zbt_updates: st.zbt_updates,
        }
    }

    pub fn effective_preset(&self) -> String {
        let eng = self.session.engine();
        if self.session.dictionary().is_some() {
            format!("{}+mozc-lattice", eng.spec().preset)
        } else {
            eng.spec().preset.clone()
        }
    }

    pub fn tray_summary(&self, endpoint: &str) -> TrayStatusSummary {
        let st = self.session.engine().stats();
        TrayStatusSummary {
            version: env!("CARGO_PKG_VERSION").to_string(),
            preset: self.effective_preset(),
            model_path: self.model_path.clone(),
            endpoint: endpoint.to_string(),
            committed_clauses: st.committed_clauses,
            zbt_updates: st.zbt_updates,
            state_bytes: st.state_bytes as u64,
            live_conversion: self.session.is_live_conversion(),
            auto_jpen: self.session.is_auto_jpen(),
            incognito_mode: self.session.config().incognito_mode,
            forced_input_mode: to_wire_forced_mode(self.session.forced_input_mode()),
            user_lexicon_entries: self.session.user_lexicon().len(),
            user_data_dir: self.user_data_dir(),
        }
    }

    /// Resolves the active per-user data directory (`%LOCALAPPDATA%\halfcut` or configured delta parent).
    pub fn user_data_dir(&self) -> Option<PathBuf> {
        self.auto_save_delta
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .filter(|p| !p.as_os_str().is_empty())
            .or_else(|| {
                default_user_delta_path()
                    .and_then(|p| p.parent().map(Path::to_path_buf))
                    .filter(|p| !p.as_os_str().is_empty())
            })
    }

    fn configured_data_dir(&self) -> Option<PathBuf> {
        self.auto_save_delta
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .filter(|p| !p.as_os_str().is_empty())
    }

    /// Ensures `user_lexicon.tsv` exists on disk inside `user_data_dir` and returns its path.
    pub fn ensure_user_lexicon_file(&self) -> Result<PathBuf, String> {
        let dir = self
            .user_data_dir()
            .ok_or_else(|| "ユーザーデータディレクトリを特定できません".to_string())?;
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("フォルダ作成に失敗しました ({}): {e}", dir.display()))?;
        let lex_path = dir.join("user_lexicon.tsv");
        if !lex_path.is_file() {
            self.session.user_lexicon().save_to_file(&lex_path)?;
        }
        Ok(lex_path)
    }

    /// Reloads `user_lexicon.tsv` from `user_data_dir` into the live `ImeSession` without overwriting disk edits.
    pub fn reload_user_lexicon_from_disk(&mut self) -> Result<usize, String> {
        let dir = self
            .user_data_dir()
            .ok_or_else(|| "ユーザーデータディレクトリを特定できません".to_string())?;
        let lex_path = dir.join("user_lexicon.tsv");
        if !lex_path.is_file() {
            return Ok(self.session.user_lexicon().len());
        }
        let lex = UserLexicon::load_from_file(&lex_path)?;
        let count = lex.len();
        self.session.set_user_lexicon(lex);
        self.lexicon_gen = self.lexicon_gen.wrapping_add(1);
        Ok(count)
    }

    pub fn forced_input_mode(&self) -> WireForcedInputMode {
        to_wire_forced_mode(self.session.forced_input_mode())
    }

    pub fn set_forced_input_mode(&mut self, mode: WireForcedInputMode) {
        self.session.set_forced_input_mode(to_ime_forced_mode(mode));
    }

    pub const fn is_live_conversion(&self) -> bool {
        self.session.is_live_conversion()
    }

    pub fn set_live_conversion(&mut self, enabled: bool) {
        self.session.set_live_conversion(enabled);
    }

    pub const fn is_auto_jpen(&self) -> bool {
        self.session.is_auto_jpen()
    }

    pub fn set_auto_jpen(&mut self, enabled: bool) {
        self.session.set_auto_jpen(enabled);
    }

    pub fn is_incognito_mode(&self) -> bool {
        self.session.config().incognito_mode
    }

    pub fn set_incognito_mode(&mut self, enabled: bool) -> Result<(), String> {
        let mut cfg = self.session.config().clone();
        cfg.incognito_mode = enabled;
        self.session.set_config(cfg);
        self.save_config_if_configured()
    }

    pub fn active_client_id(&self) -> Option<u64> {
        self.active_client_id
    }

    pub fn cached_client_count(&self) -> usize {
        self.client_snapshots.len()
    }

    fn touch_lru(&mut self, client_id: u64) {
        if let Some(pos) = self.client_lru.iter().position(|&id| id == client_id) {
            self.client_lru.remove(pos);
        }
        self.client_lru.push_back(client_id);
    }

    fn store_client_snapshot(&mut self, client_id: u64, snap: ClientSessionSnapshot) {
        if snap == ClientSessionSnapshot::default() {
            self.client_snapshots.remove(&client_id);
            if let Some(pos) = self.client_lru.iter().position(|&id| id == client_id) {
                self.client_lru.remove(pos);
            }
            return;
        }
        self.client_snapshots.insert(client_id, snap);
        self.touch_lru(client_id);
        while self.client_snapshots.len() > MAX_CLIENT_SNAPSHOTS {
            if let Some(evicted) = self.client_lru.pop_front() {
                self.client_snapshots.remove(&evicted);
            } else {
                break;
            }
        }
    }

    fn switch_to_client(&mut self, client_id: u64) {
        if self.active_client_id == Some(client_id) {
            return;
        }
        let outgoing = self.session.take_client_snapshot();
        if let Some(prev_id) = self.active_client_id.take() {
            self.store_client_snapshot(prev_id, outgoing);
        }
        if let Some(pos) = self.client_lru.iter().position(|&id| id == client_id) {
            self.client_lru.remove(pos);
        }
        if let Some(incoming) = self.client_snapshots.remove(&client_id) {
            self.session.restore_client_snapshot(incoming);
        }
        self.active_client_id = Some(client_id);
    }

    pub fn reload_default_or_current(&mut self) -> Result<String, String> {
        self.reload_model(None)?;
        Ok(self.effective_preset())
    }

    pub fn flush_user_delta(&self) -> Result<PathBuf, String> {
        let target = self
            .auto_save_delta
            .clone()
            .or_else(default_user_delta_path)
            .ok_or_else(|| "no user delta path configured or discoverable".to_string())?;
        self.save_delta(&target)?;
        Ok(target)
    }

    pub fn load_delta(&mut self, path: &Path) -> Result<(), String> {
        let lex_path = path.with_file_name("user_lexicon.tsv");
        if lex_path.is_file() {
            match UserLexicon::load_from_file(&lex_path) {
                Ok(lex) => {
                    self.session.set_user_lexicon(lex);
                    self.lexicon_gen = self.lexicon_gen.wrapping_add(1);
                }
                Err(err) => {
                    eprintln!(
                        "halfcutd: warning: failed to load user lexicon {}: {err}",
                        lex_path.display()
                    );
                }
            }
        }
        let hist_path = path.with_file_name("user_history.tsv");
        if hist_path.is_file() {
            match UserHistory::load_from_file(&hist_path) {
                Ok(hist) => self.session.set_user_history(hist),
                Err(err) => {
                    eprintln!(
                        "halfcutd: warning: failed to load user history {}: {err}",
                        hist_path.display()
                    );
                }
            }
        }
        let delta = ZbtSessionDelta::load_from_file_or_backup(path)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no valid ZBT delta found at {}", path.display()))?;
        self.session.engine_mut().import_zbt_delta(&delta)
    }

    pub fn save_delta(&self, path: &Path) -> Result<(), String> {
        let delta = self.session.engine().export_zbt_delta();
        persist_bundle(
            path,
            &delta,
            self.session.user_lexicon(),
            self.session.user_history(),
        )
    }

    fn save_config_if_configured(&self) -> Result<(), String> {
        let Some(dir) = self.configured_data_dir() else {
            return Ok(());
        };
        let cfg_path = dir.join("config.toml");
        if let Err(err) = self.session.config().save_to_file(&cfg_path) {
            let msg = format!("failed to save config {}: {err}", cfg_path.display());
            eprintln!("halfcutd: error: {msg}");
            return Err(msg);
        }
        Ok(())
    }

    fn save_lexicon_if_configured(&self) -> Result<(), String> {
        let Some(dir) = self.configured_data_dir() else {
            return Ok(());
        };
        let lex_path = dir.join("user_lexicon.tsv");
        if let Err(err) = self.session.user_lexicon().save_to_file(&lex_path) {
            let msg = format!("failed to save user lexicon {}: {err}", lex_path.display());
            eprintln!("halfcutd: error: {msg}");
            return Err(msg);
        }
        Ok(())
    }

    fn save_history_and_delta_if_configured(&mut self) -> Result<(), String> {
        let Some(delta_path) = self.auto_save_delta.clone() else {
            return Ok(());
        };
        ensure_dir_for_file(&delta_path)?;
        let mut first_err: Option<String> = None;

        let hist_path = delta_path.with_file_name("user_history.tsv");
        if let Err(err) = self.session.user_history().save_to_file(&hist_path) {
            let msg = format!("failed to save user history {}: {err}", hist_path.display());
            eprintln!("halfcutd: error: {msg}");
            first_err.get_or_insert(msg);
        }

        let delta = self.session.engine().export_zbt_delta();
        if let Err(err) = delta.save_to_file(&delta_path) {
            let msg = format!("failed to save ZBT delta {}: {err}", delta_path.display());
            eprintln!("halfcutd: error: {msg}");
            first_err.get_or_insert(msg);
        }

        if first_err.is_none() {
            self.dirty_commits = 0;
            self.last_flush = Instant::now();
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    fn save_all_if_configured(&mut self) -> Result<(), String> {
        let Some(delta_path) = self.auto_save_delta.clone() else {
            return Ok(());
        };
        let res = self.save_delta(&delta_path);
        if res.is_ok() {
            self.dirty_commits = 0;
            self.last_flush = Instant::now();
        }
        res
    }

    pub fn maybe_auto_flush(&mut self) {
        if self.auto_save_delta.is_none() || self.dirty_commits == 0 {
            return;
        }
        if self.dirty_commits >= AUTO_FLUSH_COMMITS
            || self.last_flush.elapsed() >= AUTO_FLUSH_INTERVAL
        {
            let _ = self.save_history_and_delta_if_configured();
        }
    }

    fn resolve_safe_delta_path(&self, requested: &str) -> Result<PathBuf, String> {
        let trimmed = requested.trim();
        if trimmed.is_empty() {
            return self
                .auto_save_delta
                .clone()
                .or_else(default_user_delta_path)
                .ok_or_else(|| "no user delta path configured or discoverable".to_string());
        }

        if trimmed.contains('\0') {
            return Err("SaveDelta path contains NUL byte".to_string());
        }
        if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains(':') {
            return Err(format!(
                "SaveDelta path must be a plain filename under user_data_dir: {trimmed}"
            ));
        }

        let req_path = Path::new(trimmed);
        let mut comps = req_path.components();
        let file_name = match (comps.next(), comps.next()) {
            (Some(Component::Normal(name)), None) => name,
            _ => {
                return Err(format!(
                    "SaveDelta path must be a plain filename under user_data_dir: {trimmed}"
                ));
            }
        };

        let base_dir = self
            .user_data_dir()
            .ok_or_else(|| "no user data directory configured or discoverable".to_string())?;
        let candidate = base_dir.join(file_name);

        if let Ok(meta) = std::fs::symlink_metadata(&candidate)
            && meta.file_type().is_symlink()
        {
            return Err(format!(
                "refusing to write SaveDelta through symlink: {}",
                candidate.display()
            ));
        }

        if base_dir.exists()
            && let Ok(canon_base) = std::fs::canonicalize(&base_dir)
            && let Ok(canon_cand) = std::fs::canonicalize(&candidate)
            && canon_cand.parent() != Some(canon_base.as_path())
        {
            return Err(format!(
                "SaveDelta target escapes user_data_dir: {}",
                candidate.display()
            ));
        }

        Ok(candidate)
    }

    fn resolve_model_path(&self, requested: Option<&str>) -> Result<PathBuf, String> {
        let target_path = match requested {
            Some(p) if !p.trim().is_empty() => PathBuf::from(p.trim()),
            _ => {
                let current = PathBuf::from(&self.model_path);
                if current.is_file() {
                    current
                } else if let Some(discovered) = discover_default_model_path() {
                    discovered
                } else {
                    return Err(
                        "no .hcpt model path specified and no default checkpoint found".to_string(),
                    );
                }
            }
        };
        validate_model_path(&target_path)?;
        Ok(target_path)
    }

    fn reload_model(&mut self, requested: Option<String>) -> Result<IpcResponse, String> {
        let target_path = self.resolve_model_path(requested.as_deref())?;
        let mut new_engine = HalfcutEngine::load_hcpt_file(&target_path)?;
        let new_dict = try_load_default_dict();
        let disk_lex = self.configured_data_dir().and_then(|dir| {
            let p = dir.join("user_lexicon.tsv");
            if !p.is_file() {
                return None;
            }
            match UserLexicon::load_from_file(&p) {
                Ok(lex) => Some(lex),
                Err(err) => {
                    eprintln!(
                        "halfcutd: warning: failed to reload user lexicon {}: {err}",
                        p.display()
                    );
                    None
                }
            }
        });

        let active_snap = self.session.take_client_snapshot();
        let saved_delta = self.session.engine().export_zbt_delta();
        if new_engine.spec().preset == saved_delta.preset
            && let Err(err) = new_engine.import_zbt_delta(&saved_delta)
        {
            eprintln!("halfcutd: warning: failed to transfer ZBT delta on model reload: {err}");
        }
        *self.session.engine_mut() = new_engine;
        if let Some(d) = new_dict {
            self.session.set_dictionary(Some(d));
        }
        if let Some(lex) = disk_lex {
            self.session.set_user_lexicon(lex);
            self.lexicon_gen = self.lexicon_gen.wrapping_add(1);
        }
        self.session.restore_client_snapshot(active_snap);
        self.model_path = target_path.to_string_lossy().into_owned();

        if let Some(ref auto_path) = self.auto_save_delta {
            let _ = persist_bundle(
                auto_path,
                &saved_delta,
                self.session.user_lexicon(),
                self.session.user_history(),
            );
            self.dirty_commits = 0;
            self.last_flush = Instant::now();
        }

        Ok(self.daemon_info_response())
    }

    pub fn handle_request(&mut self, req: IpcRequest) -> (IpcResponse, bool) {
        match req {
            IpcRequest::Ping => (IpcResponse::Pong, false),
            IpcRequest::Authenticate { .. } => (
                IpcResponse::Error("authentication must be handled on connection".to_string()),
                false,
            ),
            IpcRequest::HandleKey { client_id, key } => {
                self.switch_to_client(client_id);

                let start = Instant::now();
                let outcome = self.session.handle_key(to_ime_key(key));
                self.last_latency_us = start.elapsed().as_micros() as u64;

                let (pass_through, committed, view) = match outcome {
                    ImeOutcome::PassThrough => (true, None, self.session.view()),
                    ImeOutcome::Updated(v) => (false, None, v),
                    ImeOutcome::Committed { text, view } => {
                        if !self.session.is_incognito() {
                            self.dirty_commits = self.dirty_commits.saturating_add(1);
                            self.maybe_auto_flush();
                        }
                        (false, Some(text), view)
                    }
                    ImeOutcome::Cancelled(v) => (false, None, v),
                };

                (
                    IpcResponse::KeyOutcome {
                        pass_through,
                        committed,
                        view: to_wire_view(view),
                    },
                    false,
                )
            }
            IpcRequest::ConvertOnce { raw_keys, top_k } => {
                let start = Instant::now();
                let candidates = self.session.convert_once(&raw_keys, top_k as usize);
                self.last_latency_us = start.elapsed().as_micros() as u64;
                (IpcResponse::Candidates(candidates), false)
            }
            IpcRequest::CommitExplicit {
                raw_keys,
                committed_text,
            } => {
                let start = Instant::now();
                self.session.commit_explicit(&raw_keys, &committed_text);
                self.last_latency_us = start.elapsed().as_micros() as u64;
                if !self.session.is_incognito() {
                    self.dirty_commits = self.dirty_commits.saturating_add(1);
                    self.maybe_auto_flush();
                }
                (IpcResponse::Ack, false)
            }
            IpcRequest::TeachCommit {
                raw_keys,
                committed_text,
            } => {
                let start = Instant::now();
                self.session.teach_commit(&raw_keys, &committed_text);
                self.lexicon_gen = self.lexicon_gen.wrapping_add(1);
                let persist_res = self.save_all_if_configured();
                self.last_latency_us = start.elapsed().as_micros() as u64;
                match persist_res {
                    Ok(()) => (IpcResponse::Ack, false),
                    Err(err) => (IpcResponse::Error(err), false),
                }
            }
            IpcRequest::RestorePreedit {
                client_id,
                raw_keys,
            } => {
                self.switch_to_client(client_id);
                let start = Instant::now();
                let view = self.session.restore_preedit(&raw_keys);
                self.last_latency_us = start.elapsed().as_micros() as u64;
                (
                    IpcResponse::KeyOutcome {
                        pass_through: false,
                        committed: None,
                        view: to_wire_view(view),
                    },
                    false,
                )
            }
            IpcRequest::ResetPreedit { client_id } => {
                if client_id == 0 {
                    let _ = self.session.reset_preedit();
                    self.client_snapshots.clear();
                    self.client_lru.clear();
                    self.active_client_id = None;
                } else if self.active_client_id == Some(client_id) {
                    let _ = self.session.reset_preedit();
                } else if self.client_snapshots.contains_key(&client_id) {
                    let prev = self.active_client_id;
                    self.switch_to_client(client_id);
                    let _ = self.session.reset_preedit();
                    if let Some(prev_id) = prev {
                        self.switch_to_client(prev_id);
                    }
                }
                (IpcResponse::Ack, false)
            }
            IpcRequest::SetSurroundingText {
                client_id,
                before,
                after,
            } => {
                self.switch_to_client(client_id);
                self.session.set_surrounding_text(&before, &after);
                (IpcResponse::Ack, false)
            }
            IpcRequest::SetClientIncognito {
                client_id,
                incognito,
            } => {
                self.switch_to_client(client_id);
                self.session.set_client_incognito(incognito);
                (IpcResponse::Ack, false)
            }
            IpcRequest::Reconvert { client_id, surface } => {
                self.switch_to_client(client_id);
                let start = Instant::now();
                let view = self.session.reconvert(&surface);
                self.last_latency_us = start.elapsed().as_micros() as u64;
                (
                    IpcResponse::KeyOutcome {
                        pass_through: false,
                        committed: None,
                        view: to_wire_view(view),
                    },
                    false,
                )
            }
            IpcRequest::DeleteCandidateHistory { reading, surface } => {
                let _ = self.session.delete_candidate_history(&reading, &surface);
                match self.save_history_and_delta_if_configured() {
                    Ok(()) => (IpcResponse::Ack, false),
                    Err(err) => (IpcResponse::Error(err), false),
                }
            }
            IpcRequest::ResetLearning => {
                self.session.reset_learning();
                match self.save_history_and_delta_if_configured() {
                    Ok(()) => (IpcResponse::Ack, false),
                    Err(err) => (IpcResponse::Error(err), false),
                }
            }
            IpcRequest::ResetSession => {
                self.session.reset_all();
                self.active_client_id = None;
                self.client_snapshots.clear();
                self.client_lru.clear();
                self.last_latency_us = 0;
                (IpcResponse::Ack, false)
            }
            IpcRequest::GetStats => {
                let st = self.session.engine().stats();
                (
                    IpcResponse::Stats {
                        state_bytes: st.state_bytes as u64,
                        committed_clauses: st.committed_clauses,
                        zbt_updates: st.zbt_updates,
                        last_latency_us: self.last_latency_us,
                    },
                    false,
                )
            }
            IpcRequest::SaveDelta { path } => match self.resolve_safe_delta_path(&path) {
                Ok(safe_path) => match self.save_delta(&safe_path) {
                    Ok(()) => {
                        if self.auto_save_delta.as_deref() == Some(safe_path.as_path()) {
                            self.dirty_commits = 0;
                            self.last_flush = Instant::now();
                        }
                        (IpcResponse::Ack, false)
                    }
                    Err(err) => (IpcResponse::Error(err), false),
                },
                Err(err) => (IpcResponse::Error(err), false),
            },
            IpcRequest::Shutdown => {
                if let Err(err) = self.save_all_if_configured() {
                    return (IpcResponse::Error(err), true);
                }
                (IpcResponse::Ack, true)
            }
            IpcRequest::GetDaemonInfo => (self.daemon_info_response(), false),
            IpcRequest::ReloadModel { model_path } => match self.reload_model(model_path) {
                Ok(info) => (info, false),
                Err(err) => (IpcResponse::Error(err), false),
            },
            IpcRequest::GetImeMode => (
                IpcResponse::ImeMode {
                    live_conversion: self.session.is_live_conversion(),
                    auto_jpen: self.session.is_auto_jpen(),
                },
                false,
            ),
            IpcRequest::SetImeMode {
                live_conversion,
                auto_jpen,
            } => {
                self.session.set_live_conversion(live_conversion);
                self.session.set_auto_jpen(auto_jpen);
                if let Err(err) = self.save_config_if_configured() {
                    return (IpcResponse::Error(err), false);
                }
                (
                    IpcResponse::ImeMode {
                        live_conversion: self.session.is_live_conversion(),
                        auto_jpen: self.session.is_auto_jpen(),
                    },
                    false,
                )
            }
            IpcRequest::GetForcedInputMode => (
                IpcResponse::ForcedInputMode(self.forced_input_mode()),
                false,
            ),
            IpcRequest::SetForcedInputMode { mode } => {
                self.set_forced_input_mode(mode);
                (
                    IpcResponse::ForcedInputMode(self.forced_input_mode()),
                    false,
                )
            }
            IpcRequest::GetConfig => (IpcResponse::Config(to_wire_config(self.session.config())), false),
            IpcRequest::SetConfig(wire_cfg) => {
                self.session.set_config(to_ime_config(wire_cfg));
                match self.save_config_if_configured() {
                    Ok(()) => (IpcResponse::Ack, false),
                    Err(err) => (IpcResponse::Error(err), false),
                }
            }
            IpcRequest::ListUserLexicon => {
                let entries = self
                    .session
                    .user_lexicon()
                    .entries()
                    .iter()
                    .map(to_wire_lex_entry)
                    .collect();
                (IpcResponse::UserLexicon(entries), false)
            }
            IpcRequest::AddUserLexiconEntry {
                raw_key,
                reading_hira,
                surface,
                pos,
                comment,
            } => {
                let ok = self.session.user_lexicon_mut().add_entry(
                    &raw_key,
                    &reading_hira,
                    &surface,
                    to_ime_pos(pos),
                    &comment,
                );
                if !ok {
                    return (
                        IpcResponse::Error("invalid user lexicon entry".to_string()),
                        false,
                    );
                }
                self.lexicon_gen = self.lexicon_gen.wrapping_add(1);
                match self.save_lexicon_if_configured() {
                    Ok(()) => (IpcResponse::Ack, false),
                    Err(err) => (IpcResponse::Error(err), false),
                }
            }
            IpcRequest::RemoveUserLexiconEntry {
                reading_or_raw,
                surface,
            } => {
                let removed = self
                    .session
                    .user_lexicon_mut()
                    .remove_entry(&reading_or_raw, &surface);
                if removed {
                    self.lexicon_gen = self.lexicon_gen.wrapping_add(1);
                    if let Err(err) = self.save_lexicon_if_configured() {
                        return (IpcResponse::Error(err), false);
                    }
                }
                (IpcResponse::Ack, false)
            }
            IpcRequest::ImportUserLexicon { content } => {
                let count = self.session.user_lexicon_mut().import_text(&content);
                self.lexicon_gen = self.lexicon_gen.wrapping_add(1);
                if let Err(err) = self.save_lexicon_if_configured() {
                    return (IpcResponse::Error(err), false);
                }
                (
                    IpcResponse::ImportedCount(count.min(u32::MAX as usize) as u32),
                    false,
                )
            }
            IpcRequest::ExportUserLexicon { format } => (
                IpcResponse::ExportedText(self.session.user_lexicon().export_format(&format)),
                false,
            ),
        }
    }
}

/// Non-blocking model hot-reload: performs all `.hcpt` / dictionary / lexicon disk I/O
/// outside `Mutex<DaemonCore>`, holding the lock only briefly to transfer ZBT delta and swap engines
/// while keeping the active client's preedit intact.
fn execute_reload_model(core: &Arc<Mutex<DaemonCore>>, requested: Option<String>) -> IpcResponse {
    let (target_path, configured_dir, auto_save_delta, lex_gen_before) = {
        let guard = match core.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let target = match guard.resolve_model_path(requested.as_deref()) {
            Ok(p) => p,
            Err(err) => return IpcResponse::Error(err),
        };
        (
            target,
            guard.configured_data_dir(),
            guard.auto_save_delta.clone(),
            guard.lexicon_gen,
        )
    };

    // Perform heavy disk I/O and engine construction OUTSIDE the lock.
    let mut new_engine = match HalfcutEngine::load_hcpt_file(&target_path) {
        Ok(e) => e,
        Err(err) => return IpcResponse::Error(err),
    };
    let new_dict = try_load_default_dict();
    let disk_lex = configured_dir.and_then(|dir| {
        let p = dir.join("user_lexicon.tsv");
        if !p.is_file() {
            return None;
        }
        match UserLexicon::load_from_file(&p) {
            Ok(lex) => Some(lex),
            Err(err) => {
                eprintln!(
                    "halfcutd: warning: failed to reload user lexicon {}: {err}",
                    p.display()
                );
                None
            }
        }
    });

    // Brief critical section (< 1 ms): transfer ZBT delta, swap engine, preserve active preedit.
    let (info, flush_payload) = {
        let mut guard = match core.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let active_snap = guard.session.take_client_snapshot();
        let saved_delta = guard.session.engine().export_zbt_delta();
        if new_engine.spec().preset == saved_delta.preset
            && let Err(err) = new_engine.import_zbt_delta(&saved_delta)
        {
            eprintln!("halfcutd: warning: failed to transfer ZBT delta on model reload: {err}");
        }
        *guard.session.engine_mut() = new_engine;
        if let Some(d) = new_dict {
            guard.session.set_dictionary(Some(d));
        }
        if guard.lexicon_gen == lex_gen_before
            && let Some(lex) = disk_lex
        {
            guard.session.set_user_lexicon(lex);
            guard.lexicon_gen = guard.lexicon_gen.wrapping_add(1);
        }
        guard.session.restore_client_snapshot(active_snap);
        guard.model_path = target_path.to_string_lossy().into_owned();
        let info = guard.daemon_info_response();
        let flush_payload = auto_save_delta.map(|path| {
            let lex = guard.session.user_lexicon().clone();
            let hist = guard.session.user_history().clone();
            (path, saved_delta, lex, hist)
        });
        (info, flush_payload)
    };

    // Persist backup OUTSIDE the lock.
    if let Some((path, delta, lex, hist)) = flush_payload
        && persist_bundle(&path, &delta, &lex, &hist).is_ok()
    {
        let mut guard = match core.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.dirty_commits = 0;
        guard.last_flush = Instant::now();
    }

    info
}

const fn to_wire_forced_mode(mode: ImeForcedInputMode) -> WireForcedInputMode {
    match mode {
        ImeForcedInputMode::Auto => WireForcedInputMode::Auto,
        ImeForcedInputMode::Hiragana => WireForcedInputMode::Hiragana,
        ImeForcedInputMode::Katakana => WireForcedInputMode::Katakana,
        ImeForcedInputMode::HalfKatakana => WireForcedInputMode::HalfKatakana,
    }
}

const fn to_ime_forced_mode(mode: WireForcedInputMode) -> ImeForcedInputMode {
    match mode {
        WireForcedInputMode::Auto => ImeForcedInputMode::Auto,
        WireForcedInputMode::Hiragana => ImeForcedInputMode::Hiragana,
        WireForcedInputMode::Katakana => ImeForcedInputMode::Katakana,
        WireForcedInputMode::HalfKatakana => ImeForcedInputMode::HalfKatakana,
    }
}

fn to_wire_config(cfg: &ImeConfig) -> WireImeConfig {
    WireImeConfig {
        live_conversion: cfg.live_conversion,
        auto_jpen: cfg.auto_jpen,
        prediction_enabled: cfg.prediction_enabled,
        special_convert_enabled: cfg.special_convert_enabled,
        incognito_mode: cfg.incognito_mode,
        initial_ime_enabled: cfg.initial_ime_enabled,
        ctrl_double_tap_teach: cfg.ctrl_double_tap_teach,
        input_method: match cfg.input_method {
            InputMethod::Romaji => WireInputMethod::Romaji,
            InputMethod::JisKana => WireInputMethod::JisKana,
        },
        keymap_preset: match cfg.keymap_preset {
            KeymapPreset::Halfcut => WireKeymapPreset::Halfcut,
            KeymapPreset::MsIme => WireKeymapPreset::MsIme,
            KeymapPreset::Google => WireKeymapPreset::Google,
            KeymapPreset::Atok => WireKeymapPreset::Atok,
        },
        punctuation_style: match cfg.punctuation_style {
            PunctuationStyle::ToutenKuten => WirePunctuationStyle::ToutenKuten,
            PunctuationStyle::CommaPeriod => WirePunctuationStyle::CommaPeriod,
            PunctuationStyle::ToutenPeriod => WirePunctuationStyle::ToutenPeriod,
            PunctuationStyle::CommaKuten => WirePunctuationStyle::CommaKuten,
        },
        space_width: match cfg.space_width {
            SpaceWidth::Context => WireSpaceWidth::Context,
            SpaceWidth::Half => WireSpaceWidth::Half,
            SpaceWidth::Full => WireSpaceWidth::Full,
        },
        show_annotations: cfg.show_annotations,
        candidates_per_page: cfg.candidates_per_page.clamp(1, 20),
        excluded_apps: cfg.excluded_apps.clone(),
    }
}

fn to_ime_config(cfg: WireImeConfig) -> ImeConfig {
    ImeConfig {
        live_conversion: cfg.live_conversion,
        auto_jpen: cfg.auto_jpen,
        prediction_enabled: cfg.prediction_enabled,
        special_convert_enabled: cfg.special_convert_enabled,
        incognito_mode: cfg.incognito_mode,
        initial_ime_enabled: cfg.initial_ime_enabled,
        ctrl_double_tap_teach: cfg.ctrl_double_tap_teach,
        input_method: match cfg.input_method {
            WireInputMethod::Romaji => InputMethod::Romaji,
            WireInputMethod::JisKana => InputMethod::JisKana,
        },
        keymap_preset: match cfg.keymap_preset {
            WireKeymapPreset::Halfcut => KeymapPreset::Halfcut,
            WireKeymapPreset::MsIme => KeymapPreset::MsIme,
            WireKeymapPreset::Google => KeymapPreset::Google,
            WireKeymapPreset::Atok => KeymapPreset::Atok,
        },
        punctuation_style: match cfg.punctuation_style {
            WirePunctuationStyle::ToutenKuten => PunctuationStyle::ToutenKuten,
            WirePunctuationStyle::CommaPeriod => PunctuationStyle::CommaPeriod,
            WirePunctuationStyle::ToutenPeriod => PunctuationStyle::ToutenPeriod,
            WirePunctuationStyle::CommaKuten => PunctuationStyle::CommaKuten,
        },
        space_width: match cfg.space_width {
            WireSpaceWidth::Context => SpaceWidth::Context,
            WireSpaceWidth::Half => SpaceWidth::Half,
            WireSpaceWidth::Full => SpaceWidth::Full,
        },
        show_annotations: cfg.show_annotations,
        candidates_per_page: cfg.candidates_per_page.clamp(1, 20),
        excluded_apps: cfg.excluded_apps,
    }
}

const fn to_wire_pos(pos: UserPos) -> WireUserPos {
    match pos {
        UserPos::Noun => WireUserPos::Noun,
        UserPos::ProperNoun => WireUserPos::ProperNoun,
        UserPos::SahenNoun => WireUserPos::SahenNoun,
        UserPos::VerbGodanKa => WireUserPos::VerbGodanKa,
        UserPos::VerbGodanGa => WireUserPos::VerbGodanGa,
        UserPos::VerbGodanSa => WireUserPos::VerbGodanSa,
        UserPos::VerbGodanTa => WireUserPos::VerbGodanTa,
        UserPos::VerbGodanNa => WireUserPos::VerbGodanNa,
        UserPos::VerbGodanBa => WireUserPos::VerbGodanBa,
        UserPos::VerbGodanMa => WireUserPos::VerbGodanMa,
        UserPos::VerbGodanRa => WireUserPos::VerbGodanRa,
        UserPos::VerbGodanWa => WireUserPos::VerbGodanWa,
        UserPos::VerbIchidan => WireUserPos::VerbIchidan,
        UserPos::AdjectiveI => WireUserPos::AdjectiveI,
        UserPos::AdjectiveNa => WireUserPos::AdjectiveNa,
        UserPos::Adverb => WireUserPos::Adverb,
        UserPos::Suppression => WireUserPos::Suppression,
    }
}

const fn to_ime_pos(pos: WireUserPos) -> UserPos {
    match pos {
        WireUserPos::Noun => UserPos::Noun,
        WireUserPos::ProperNoun => UserPos::ProperNoun,
        WireUserPos::SahenNoun => UserPos::SahenNoun,
        WireUserPos::VerbGodanKa => UserPos::VerbGodanKa,
        WireUserPos::VerbGodanGa => UserPos::VerbGodanGa,
        WireUserPos::VerbGodanSa => UserPos::VerbGodanSa,
        WireUserPos::VerbGodanTa => UserPos::VerbGodanTa,
        WireUserPos::VerbGodanNa => UserPos::VerbGodanNa,
        WireUserPos::VerbGodanBa => UserPos::VerbGodanBa,
        WireUserPos::VerbGodanMa => UserPos::VerbGodanMa,
        WireUserPos::VerbGodanRa => UserPos::VerbGodanRa,
        WireUserPos::VerbGodanWa => UserPos::VerbGodanWa,
        WireUserPos::VerbIchidan => UserPos::VerbIchidan,
        WireUserPos::AdjectiveI => UserPos::AdjectiveI,
        WireUserPos::AdjectiveNa => UserPos::AdjectiveNa,
        WireUserPos::Adverb => UserPos::Adverb,
        WireUserPos::Suppression => UserPos::Suppression,
    }
}

fn to_wire_lex_entry(e: &UserLexEntry) -> WireUserLexEntry {
    WireUserLexEntry {
        raw_key: e.raw_key.clone(),
        reading_hira: e.reading_hira.clone(),
        surface: e.surface.clone(),
        pos: to_wire_pos(e.pos),
        comment: e.comment.clone(),
        hits: e.hits,
    }
}

fn to_ime_key(key: WireKey) -> KeyInput {
    match key {
        WireKey::Char(ch) => KeyInput::Char(ch),
        WireKey::Backspace => KeyInput::Backspace,
        WireKey::Space => KeyInput::Space,
        WireKey::ShiftSpace => KeyInput::ShiftSpace,
        WireKey::Tab => KeyInput::Tab,
        WireKey::Enter => KeyInput::Enter,
        WireKey::Escape => KeyInput::Escape,
        WireKey::F6 => KeyInput::F6,
        WireKey::F7 => KeyInput::F7,
        WireKey::F8 => KeyInput::F8,
        WireKey::F9 => KeyInput::F9,
        WireKey::F10 => KeyInput::F10,
        WireKey::CommitHiragana => KeyInput::CommitHiragana,
        WireKey::CommitKatakana => KeyInput::CommitKatakana,
        WireKey::CommitHalfKatakana => KeyInput::CommitHalfKatakana,
        WireKey::CommitFullAscii => KeyInput::CommitFullAscii,
        WireKey::CommitAscii => KeyInput::CommitAscii,
        WireKey::TogglePreeditLang => KeyInput::TogglePreeditLang,
        WireKey::ForceJapanese => KeyInput::ForceJapanese,
        WireKey::Select(idx) => KeyInput::CandidateIndex(idx as usize),
        WireKey::Left => KeyInput::Left,
        WireKey::Right => KeyInput::Right,
        WireKey::ShiftLeft => KeyInput::ShiftLeft,
        WireKey::ShiftRight => KeyInput::ShiftRight,
        WireKey::Home => KeyInput::Home,
        WireKey::End => KeyInput::End,
        WireKey::Delete => KeyInput::Delete,
        WireKey::PageUp => KeyInput::PageUp,
        WireKey::PageDown => KeyInput::PageDown,
        WireKey::Up => KeyInput::Up,
        WireKey::Down => KeyInput::Down,
        WireKey::PartialCommit => KeyInput::PartialCommit,
        WireKey::UndoCommit => KeyInput::UndoCommit,
        WireKey::DeleteHistory => KeyInput::DeleteHistory,
        WireKey::KanaChar(ch) => KeyInput::KanaChar(ch),
    }
}

fn to_wire_view(view: ImeView) -> WireImeView {
    let composing = view.phase != ImePhase::Idle;
    let selecting = view.phase == ImePhase::Selecting;
    WireImeView {
        composing,
        selecting,
        is_prediction: view.is_prediction,
        raw_preedit: view.raw_preedit,
        display_preedit: view.display_preedit,
        caret_pos: view.caret_pos.min(u32::MAX as usize) as u32,
        segments: view
            .segments
            .into_iter()
            .map(|s| WireSegment {
                display: s.display,
                reading: s.reading,
            })
            .collect(),
        focused_segment: view.focused_segment.min(u16::MAX as usize) as u16,
        candidates: view.candidates,
        candidate_annotations: view.candidate_annotations,
        selected_idx: view.selected_idx.min(u16::MAX as usize) as u16,
    }
}

/// Returns true for read/input operations allowed from sandboxed Windows AppContainer peers
/// over the owner+AppContainer Named Pipe when they cannot read `ipc.token`.
/// All configuration, lexicon mutation, persistence, learning reset, and shutdown commands
/// strictly require an authenticated session.
fn is_app_container_allowed_request(req: &IpcRequest) -> bool {
    matches!(
        req,
        IpcRequest::HandleKey { .. }
            | IpcRequest::SetSurroundingText { .. }
            | IpcRequest::SetClientIncognito { .. }
            | IpcRequest::Reconvert { .. }
            | IpcRequest::RestorePreedit { .. }
            | IpcRequest::ResetPreedit { .. }
            | IpcRequest::ConvertOnce { .. }
            | IpcRequest::GetConfig
            | IpcRequest::GetImeMode
            | IpcRequest::GetForcedInputMode
            | IpcRequest::GetStats
            | IpcRequest::GetDaemonInfo
    )
}

enum ServerStream {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(UnixStream),
    #[cfg(windows)]
    Pipe(WinNamedPipeStream),
}

impl ServerStream {
    fn is_named_pipe(&self) -> bool {
        #[cfg(windows)]
        {
            matches!(self, ServerStream::Pipe(_))
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    fn is_app_container_peer(&self) -> bool {
        #[cfg(windows)]
        {
            match self {
                ServerStream::Pipe(p) => p.is_client_app_container(),
                _ => false,
            }
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
}

impl Read for ServerStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            ServerStream::Tcp(s) => s.read(buf),
            #[cfg(unix)]
            ServerStream::Unix(s) => s.read(buf),
            #[cfg(windows)]
            ServerStream::Pipe(s) => s.read(buf),
        }
    }
}

impl Write for ServerStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            ServerStream::Tcp(s) => s.write(buf),
            #[cfg(unix)]
            ServerStream::Unix(s) => s.write(buf),
            #[cfg(windows)]
            ServerStream::Pipe(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            ServerStream::Tcp(s) => s.flush(),
            #[cfg(unix)]
            ServerStream::Unix(s) => s.flush(),
            #[cfg(windows)]
            ServerStream::Pipe(s) => s.flush(),
        }
    }
}

enum DaemonListener {
    Tcp(TcpListener),
    #[cfg(unix)]
    Unix {
        listener: UnixListener,
        path: PathBuf,
    },
    #[cfg(windows)]
    Pipe(WinNamedPipeListener),
}

#[cfg(unix)]
impl Drop for DaemonListener {
    fn drop(&mut self) {
        if let DaemonListener::Unix { path, .. } = self {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(unix)]
fn ensure_unix_socket_parent_mode(parent: &Path) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    if parent.as_os_str().is_empty() {
        return Ok(());
    }
    let existed = parent.exists();
    if !existed {
        std::fs::create_dir_all(parent)?;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
        return Ok(());
    }
    let meta = std::fs::symlink_metadata(parent)?;
    if meta.file_type().is_symlink() {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            format!(
                "refusing to bind Unix socket inside symlink directory {}",
                parent.display()
            ),
        ));
    }
    // Never attempt to chmod shared sticky system temp directories such as `/tmp`.
    let is_sticky = (meta.mode() & 0o1000) != 0;
    let is_xdg_root = std::env::var_os("XDG_RUNTIME_DIR")
        .is_some_and(|dir| Path::new(&dir) == parent);
    if !is_sticky && !is_xdg_root {
        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

impl DaemonListener {
    fn bind(endpoint: &str) -> io::Result<(Self, String)> {
        if endpoint.starts_with("pipe://") || endpoint.starts_with(r"\\.\pipe\") {
            #[cfg(windows)]
            {
                let listener = WinNamedPipeListener::bind(endpoint)?;
                let bound = format!("pipe://{}", listener.pipe_name());
                return Ok((DaemonListener::Pipe(listener), bound));
            }
            #[cfg(not(windows))]
            {
                return Err(io::Error::new(
                    ErrorKind::Unsupported,
                    format!(
                        "Windows named pipe endpoint is not supported on this platform: {endpoint}"
                    ),
                ));
            }
        }

        if let Some(addr) = endpoint.strip_prefix("tcp://") {
            let listener = TcpListener::bind(addr)?;
            listener.set_nonblocking(true)?;
            let bound = listener.local_addr()?.to_string();
            return Ok((DaemonListener::Tcp(listener), bound));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let unix_path = endpoint
                .strip_prefix("unix://")
                .or_else(|| endpoint.starts_with('/').then_some(endpoint));
            if let Some(raw_path) = unix_path {
                let path = PathBuf::from(raw_path);
                if let Some(parent) = path.parent() {
                    ensure_unix_socket_parent_mode(parent)?;
                }
                if path.exists() {
                    let _ = std::fs::remove_file(&path);
                }
                let listener = UnixListener::bind(&path)?;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
                listener.set_nonblocking(true)?;
                let bound = format!("unix://{}", path.display());
                return Ok((DaemonListener::Unix { listener, path }, bound));
            }
        }

        let listener = TcpListener::bind(endpoint)?;
        listener.set_nonblocking(true)?;
        let bound = listener.local_addr()?.to_string();
        Ok((DaemonListener::Tcp(listener), bound))
    }

    fn accept(&mut self) -> io::Result<ServerStream> {
        match self {
            DaemonListener::Tcp(listener) => {
                let (stream, _) = listener.accept()?;
                stream.set_nonblocking(false)?;
                stream.set_nodelay(true)?;
                stream.set_read_timeout(Some(IPC_IO_TIMEOUT))?;
                stream.set_write_timeout(Some(IPC_IO_TIMEOUT))?;
                Ok(ServerStream::Tcp(stream))
            }
            #[cfg(unix)]
            DaemonListener::Unix { listener, .. } => {
                let (stream, _) = listener.accept()?;
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(IPC_IO_TIMEOUT))?;
                stream.set_write_timeout(Some(IPC_IO_TIMEOUT))?;
                Ok(ServerStream::Unix(stream))
            }
            #[cfg(windows)]
            DaemonListener::Pipe(listener) => match listener.accept_timeout(Duration::from_millis(25))? {
                Some(mut stream) => {
                    stream.set_read_timeout(Some(IPC_IO_TIMEOUT))?;
                    stream.set_write_timeout(Some(IPC_IO_TIMEOUT))?;
                    Ok(ServerStream::Pipe(stream))
                }
                None => Err(io::Error::new(ErrorKind::WouldBlock, "pipe accept timed out")),
            },
        }
    }
}

struct ConnGuard(Arc<AtomicUsize>);

impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_conn_slot(active: &Arc<AtomicUsize>) -> Option<ConnGuard> {
    let mut cur = active.load(Ordering::Relaxed);
    loop {
        if cur >= MAX_CONCURRENT_CONNS {
            return None;
        }
        match active.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(ConnGuard(Arc::clone(active))),
            Err(actual) => cur = actual,
        }
    }
}

fn notify_shutdown_hook(hook: &ShutdownHook) {
    if let Ok(guard) = hook.lock()
        && let Some(ref cb) = *guard
    {
        cb();
    }
}

fn handle_client(
    mut stream: ServerStream,
    core: Arc<Mutex<DaemonCore>>,
    shutdown: Arc<AtomicBool>,
    on_shutdown: ShutdownHook,
    expected_token: Option<[u8; 32]>,
    _conn_guard: ConnGuard,
) {
    let is_named_pipe = stream.is_named_pipe();
    let mut app_container_checked = false;
    let mut is_app_container = false;
    let mut authenticated = false;

    loop {
        let payload = match read_frame(&mut stream) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == ErrorKind::UnexpectedEof => break,
            Err(_) => break,
        };

        let (resp, should_shutdown) = match decode_request(&payload) {
            Ok(IpcRequest::Ping) => (IpcResponse::Pong, false),
            Ok(IpcRequest::Authenticate { token }) => match expected_token {
                Some(ref expected) => {
                    if verify_auth_token(expected, &token) {
                        authenticated = true;
                        (IpcResponse::Ack, false)
                    } else {
                        authenticated = false;
                        (
                            IpcResponse::Error("unauthorized: invalid token".to_string()),
                            false,
                        )
                    }
                }
                None => {
                    authenticated = true;
                    (IpcResponse::Ack, false)
                }
            },
            Ok(req) => {
                let authorized = if authenticated || expected_token.is_none() {
                    true
                } else if is_named_pipe && is_app_container_allowed_request(&req) {
                    if !app_container_checked {
                        app_container_checked = true;
                        is_app_container = stream.is_app_container_peer();
                    }
                    is_app_container
                } else {
                    false
                };

                if !authorized {
                    (
                        IpcResponse::Error("unauthorized: authentication required".to_string()),
                        false,
                    )
                } else if let IpcRequest::ReloadModel { model_path } = req {
                    (execute_reload_model(&core, model_path), false)
                } else {
                    let mut guard = match core.lock() {
                        Ok(g) => g,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    guard.handle_request(req)
                }
            }
            Err(err) => (IpcResponse::Error(err), false),
        };

        let encoded = encode_response(&resp);
        if write_frame(&mut stream, &encoded).is_err() {
            if should_shutdown {
                shutdown.store(true, Ordering::Release);
                notify_shutdown_hook(&on_shutdown);
            }
            break;
        }

        if should_shutdown {
            shutdown.store(true, Ordering::Release);
            notify_shutdown_hook(&on_shutdown);
            break;
        }
    }
}

fn serve_loop(
    mut listener: DaemonListener,
    core: Arc<Mutex<DaemonCore>>,
    shutdown: Arc<AtomicBool>,
    on_shutdown: ShutdownHook,
    expected_token: Option<[u8; 32]>,
) {
    let active_conns = Arc::new(AtomicUsize::new(0));
    let mut last_flush_check = Instant::now();

    while !shutdown.load(Ordering::Acquire) {
        if last_flush_check.elapsed() >= Duration::from_secs(1) {
            last_flush_check = Instant::now();
            if let Ok(mut guard) = core.try_lock() {
                guard.maybe_auto_flush();
            }
        }

        match listener.accept() {
            Ok(stream) => {
                let Some(guard) = try_acquire_conn_slot(&active_conns) else {
                    eprintln!(
                        "halfcutd: warning: reached MAX_CONCURRENT_CONNS ({MAX_CONCURRENT_CONNS}); rejecting connection"
                    );
                    drop(stream);
                    continue;
                };
                let core_cloned = Arc::clone(&core);
                let shutdown_cloned = Arc::clone(&shutdown);
                let hook_cloned = Arc::clone(&on_shutdown);
                thread::spawn(move || {
                    handle_client(
                        stream,
                        core_cloned,
                        shutdown_cloned,
                        hook_cloned,
                        expected_token,
                        guard,
                    )
                });
            }
            Err(err) if err.kind() == ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                if shutdown.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

pub struct RunningDaemon {
    pub bound_endpoint: String,
    pub core: Arc<Mutex<DaemonCore>>,
    pub shutdown: Arc<AtomicBool>,
    on_shutdown: ShutdownHook,
    server_thread: Option<thread::JoinHandle<()>>,
}

impl RunningDaemon {
    pub fn start(
        config: DaemonConfig,
        engine: HalfcutEngine,
        model_path: impl Into<String>,
    ) -> io::Result<Self> {
        let (listener, bound_endpoint) = DaemonListener::bind(&config.endpoint)?;
        eprintln!("halfcutd listening on {bound_endpoint}");
        let core = Arc::new(Mutex::new(
            DaemonCore::new(engine, config.auto_save_delta).with_model_path(model_path),
        ));
        let shutdown = Arc::new(AtomicBool::new(false));
        let on_shutdown: ShutdownHook = Arc::new(Mutex::new(None));
        let expected_token = config.auth_token;

        let core_bg = Arc::clone(&core);
        let shutdown_bg = Arc::clone(&shutdown);
        let hook_bg = Arc::clone(&on_shutdown);
        let server_thread = thread::Builder::new()
            .name("halfcutd-ipc".to_string())
            .spawn(move || serve_loop(listener, core_bg, shutdown_bg, hook_bg, expected_token))?;

        Ok(Self {
            bound_endpoint,
            core,
            shutdown,
            on_shutdown,
            server_thread: Some(server_thread),
        })
    }

    pub fn set_on_shutdown_hook(&mut self, hook: Box<dyn Fn() + Send + 'static>) {
        if let Ok(mut guard) = self.on_shutdown.lock() {
            *guard = Some(hook);
        }
    }

    pub fn request_shutdown_and_save(&self) {
        if let Ok(mut guard) = self.core.lock() {
            let _ = guard.handle_request(IpcRequest::Shutdown);
        }
        self.shutdown.store(true, Ordering::Release);
        notify_shutdown_hook(&self.on_shutdown);
    }

    pub fn join_in_place(&mut self) {
        if let Some(handle) = self.server_thread.take() {
            let _ = handle.join();
        }
    }

    pub fn join(mut self) {
        self.join_in_place();
    }
}

pub fn run_server(config: DaemonConfig, engine: HalfcutEngine) -> io::Result<()> {
    run_server_with_model_path(config, engine, "<in-memory>")
}

pub fn run_server_with_model_path(
    config: DaemonConfig,
    engine: HalfcutEngine,
    model_path: impl Into<String>,
) -> io::Result<()> {
    let (listener, bound) = DaemonListener::bind(&config.endpoint)?;
    eprintln!("halfcutd listening on {bound}");
    let core = Arc::new(Mutex::new(
        DaemonCore::new(engine, config.auto_save_delta).with_model_path(model_path),
    ));
    let shutdown = Arc::new(AtomicBool::new(false));
    let on_shutdown: ShutdownHook = Arc::new(Mutex::new(None));
    serve_loop(listener, core, shutdown, on_shutdown, config.auth_token);
    Ok(())
}

pub fn spawn_in_background(
    endpoint: &str,
    engine: HalfcutEngine,
) -> io::Result<(String, thread::JoinHandle<()>)> {
    spawn_in_background_with_token(endpoint, engine, halfcut_ipc::load_auth_token().ok())
}

pub fn spawn_in_background_with_token(
    endpoint: &str,
    engine: HalfcutEngine,
    auth_token: Option<[u8; 32]>,
) -> io::Result<(String, thread::JoinHandle<()>)> {
    let (listener, bound) = DaemonListener::bind(endpoint)?;
    let core = Arc::new(Mutex::new(DaemonCore::new(engine, None)));
    let shutdown = Arc::new(AtomicBool::new(false));
    let on_shutdown: ShutdownHook = Arc::new(Mutex::new(None));
    let handle = thread::spawn(move || serve_loop(listener, core, shutdown, on_shutdown, auth_token));
    Ok((bound, handle))
}
