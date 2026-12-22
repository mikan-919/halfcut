#![forbid(unsafe_code)]

pub mod tray_assets;

use std::io::{self, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use halfcut_engine::HalfcutEngine;
use halfcut_format::ZbtSessionDelta;
use halfcut_ime::lattice::{MozcLatticeDict, discover_default_dict_path};
use halfcut_ime::{
    ForcedInputMode as ImeForcedInputMode, ImeOutcome, ImePhase, ImeSession, ImeView, KeyInput,
    UserLexicon,
};
use halfcut_ipc::{
    ForcedInputMode as WireForcedInputMode, IpcRequest, IpcResponse, WireImeView, WireKey,
    decode_request, encode_response, read_frame, write_frame,
};
use tray_assets::TrayStatusSummary;

type ShutdownHook = Arc<Mutex<Option<Box<dyn Fn() + Send + 'static>>>>;

pub struct DaemonConfig {
    pub endpoint: String,
    pub auto_save_delta: Option<PathBuf>,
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
                "warning: failed to load dictionary {}: {err}",
                path.display()
            );
            None
        }
    }
}

pub struct DaemonCore {
    session: ImeSession,
    active_client_id: Option<u32>,
    last_latency_us: u64,
    auto_save_delta: Option<PathBuf>,
    model_path: String,
}

impl DaemonCore {
    pub fn new(engine: HalfcutEngine, auto_save_delta: Option<PathBuf>) -> Self {
        let dict = try_load_default_dict();
        let mut session = ImeSession::with_dictionary(engine, dict);
        if let Some(ref delta_path) = auto_save_delta {
            let lex_path = delta_path.with_file_name("user_lexicon.tsv");
            if lex_path.is_file()
                && let Ok(lex) = UserLexicon::load_from_file(&lex_path)
            {
                session.set_user_lexicon(lex);
            }
        }
        Self {
            session,
            active_client_id: None,
            last_latency_us: 0,
            auto_save_delta,
            model_path: "<in-memory>".to_string(),
        }
    }

    pub fn with_model_path(mut self, model_path: impl Into<String>) -> Self {
        self.model_path = model_path.into();
        self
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
        if lex_path.is_file()
            && let Ok(lex) = UserLexicon::load_from_file(&lex_path)
        {
            self.session.set_user_lexicon(lex);
        }
        let delta = ZbtSessionDelta::load_from_file(path).map_err(|e| e.to_string())?;
        self.session.engine_mut().import_zbt_delta(&delta)
    }

    pub fn save_delta(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|e| {
                format!("failed to create delta directory {}: {e}", parent.display())
            })?;
        }
        let lex_path = path.with_file_name("user_lexicon.tsv");
        let _ = self.session.user_lexicon().save_to_file(&lex_path);
        let delta = self.session.engine().export_zbt_delta();
        delta.save_to_file(path).map_err(|e| e.to_string())
    }

    fn reload_model(&mut self, requested: Option<String>) -> Result<IpcResponse, String> {
        let target_path = match requested {
            Some(ref p) if !p.trim().is_empty() => PathBuf::from(p),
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

        let mut new_engine = HalfcutEngine::load_hcpt_file(&target_path)?;
        // Pick up any external manual edits made to `user_lexicon.tsv` before flushing delta.
        let _ = self.reload_user_lexicon_from_disk();
        let saved_delta = self.session.engine().export_zbt_delta();
        if let Some(ref auto_path) = self.auto_save_delta {
            let _ = self.save_delta(auto_path);
        }
        if new_engine.spec().preset == saved_delta.preset {
            let _ = new_engine.import_zbt_delta(&saved_delta);
        }

        let prev_live = self.session.is_live_conversion();
        let prev_jpen = self.session.is_auto_jpen();
        let prev_forced = self.session.forced_input_mode();
        let prev_lexicon = self.session.user_lexicon().clone();
        let dict = try_load_default_dict().or_else(|| self.session.dictionary().cloned());
        let mut next_session = ImeSession::with_dictionary(new_engine, dict);
        next_session.set_live_conversion(prev_live);
        next_session.set_auto_jpen(prev_jpen);
        next_session.set_forced_input_mode(prev_forced);
        next_session.set_user_lexicon(prev_lexicon);
        self.session = next_session;
        self.active_client_id = None;
        self.model_path = target_path.to_string_lossy().into_owned();
        Ok(self.daemon_info_response())
    }

    pub fn handle_request(&mut self, req: IpcRequest) -> (IpcResponse, bool) {
        match req {
            IpcRequest::Ping => (IpcResponse::Pong, false),
            IpcRequest::HandleKey { client_id, key } => {
                if let Some(prev_client) = self.active_client_id
                    && prev_client != client_id
                {
                    let _ = self.session.reset_preedit();
                }
                self.active_client_id = Some(client_id);

                let start = Instant::now();
                let outcome = self.session.handle_key(to_ime_key(key));
                self.last_latency_us = start.elapsed().as_micros() as u64;

                let (pass_through, committed, view) = match outcome {
                    ImeOutcome::PassThrough => (true, None, self.session.view()),
                    ImeOutcome::Updated(v) => (false, None, v),
                    ImeOutcome::Committed { text, view } => (false, Some(text), view),
                    ImeOutcome::Cancelled(v) => (false, None, v),
                };

                if view.phase == ImePhase::Idle {
                    self.active_client_id = None;
                }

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
                (IpcResponse::Ack, false)
            }
            IpcRequest::TeachCommit {
                raw_keys,
                committed_text,
            } => {
                let start = Instant::now();
                self.session.teach_commit(&raw_keys, &committed_text);
                self.active_client_id = None;
                let _ = self.flush_user_delta();
                self.last_latency_us = start.elapsed().as_micros() as u64;
                (IpcResponse::Ack, false)
            }
            IpcRequest::RestorePreedit {
                client_id,
                raw_keys,
            } => {
                if let Some(prev_client) = self.active_client_id
                    && prev_client != client_id
                {
                    let _ = self.session.reset_preedit();
                }
                let start = Instant::now();
                let view = self.session.restore_preedit(&raw_keys);
                self.last_latency_us = start.elapsed().as_micros() as u64;
                if view.phase == ImePhase::Idle {
                    self.active_client_id = None;
                } else {
                    self.active_client_id = Some(client_id);
                }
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
                if self.active_client_id == Some(client_id) || client_id == 0 {
                    let _ = self.session.reset_preedit();
                    self.active_client_id = None;
                }
                (IpcResponse::Ack, false)
            }
            IpcRequest::ResetSession => {
                self.session.reset_all();
                self.active_client_id = None;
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
            IpcRequest::SaveDelta { path } => match self.save_delta(Path::new(&path)) {
                Ok(()) => (IpcResponse::Ack, false),
                Err(err) => (IpcResponse::Error(err), false),
            },
            IpcRequest::Shutdown => {
                if let Some(ref path) = self.auto_save_delta
                    && let Err(err) = self.save_delta(path)
                {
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
        }
    }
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
    }
}

fn to_wire_view(view: ImeView) -> WireImeView {
    let composing = view.phase != ImePhase::Idle;
    let selecting = view.phase == ImePhase::Selecting;
    WireImeView {
        composing,
        selecting,
        raw_preedit: view.raw_preedit,
        display_preedit: view.display_preedit,
        candidates: view.candidates,
        selected_idx: view.selected_idx.min(u8::MAX as usize) as u8,
    }
}

enum ServerStream {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(UnixStream),
}

impl Read for ServerStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            ServerStream::Tcp(s) => s.read(buf),
            #[cfg(unix)]
            ServerStream::Unix(s) => s.read(buf),
        }
    }
}

impl Write for ServerStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            ServerStream::Tcp(s) => s.write(buf),
            #[cfg(unix)]
            ServerStream::Unix(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            ServerStream::Tcp(s) => s.flush(),
            #[cfg(unix)]
            ServerStream::Unix(s) => s.flush(),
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
}

#[cfg(unix)]
impl Drop for DaemonListener {
    fn drop(&mut self) {
        if let DaemonListener::Unix { path, .. } = self {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl DaemonListener {
    fn bind(endpoint: &str) -> io::Result<(Self, String)> {
        if let Some(addr) = endpoint.strip_prefix("tcp://") {
            let listener = TcpListener::bind(addr)?;
            listener.set_nonblocking(true)?;
            let bound = listener.local_addr()?.to_string();
            return Ok((DaemonListener::Tcp(listener), bound));
        }

        #[cfg(unix)]
        {
            let unix_path = endpoint
                .strip_prefix("unix://")
                .or_else(|| endpoint.starts_with('/').then_some(endpoint));
            if let Some(raw_path) = unix_path {
                let path = PathBuf::from(raw_path);
                if path.exists() {
                    let _ = std::fs::remove_file(&path);
                }
                let listener = UnixListener::bind(&path)?;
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

    fn accept(&self) -> io::Result<ServerStream> {
        match self {
            DaemonListener::Tcp(listener) => {
                let (stream, _) = listener.accept()?;
                stream.set_nonblocking(false)?;
                stream.set_nodelay(true)?;
                Ok(ServerStream::Tcp(stream))
            }
            #[cfg(unix)]
            DaemonListener::Unix { listener, .. } => {
                let (stream, _) = listener.accept()?;
                stream.set_nonblocking(false)?;
                Ok(ServerStream::Unix(stream))
            }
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
) {
    loop {
        let payload = match read_frame(&mut stream) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == ErrorKind::UnexpectedEof => break,
            Err(_) => break,
        };

        let (resp, should_shutdown) = match decode_request(&payload) {
            Ok(req) => {
                let mut guard = match core.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                guard.handle_request(req)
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
    listener: DaemonListener,
    core: Arc<Mutex<DaemonCore>>,
    shutdown: Arc<AtomicBool>,
    on_shutdown: ShutdownHook,
) {
    while !shutdown.load(Ordering::Acquire) {
        match listener.accept() {
            Ok(stream) => {
                let core_cloned = Arc::clone(&core);
                let shutdown_cloned = Arc::clone(&shutdown);
                let hook_cloned = Arc::clone(&on_shutdown);
                thread::spawn(move || {
                    handle_client(stream, core_cloned, shutdown_cloned, hook_cloned)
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

        let core_bg = Arc::clone(&core);
        let shutdown_bg = Arc::clone(&shutdown);
        let hook_bg = Arc::clone(&on_shutdown);
        let server_thread = thread::Builder::new()
            .name("halfcutd-ipc".to_string())
            .spawn(move || serve_loop(listener, core_bg, shutdown_bg, hook_bg))?;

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
    serve_loop(listener, core, shutdown, on_shutdown);
    Ok(())
}

pub fn spawn_in_background(
    endpoint: &str,
    engine: HalfcutEngine,
) -> io::Result<(String, thread::JoinHandle<()>)> {
    let (listener, bound) = DaemonListener::bind(endpoint)?;
    let core = Arc::new(Mutex::new(DaemonCore::new(engine, None)));
    let shutdown = Arc::new(AtomicBool::new(false));
    let on_shutdown: ShutdownHook = Arc::new(Mutex::new(None));
    let handle = thread::spawn(move || serve_loop(listener, core, shutdown, on_shutdown));
    Ok((bound, handle))
}
