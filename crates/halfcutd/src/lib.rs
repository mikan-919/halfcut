#![forbid(unsafe_code)]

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
use halfcut_ime::{ImeOutcome, ImePhase, ImeSession, ImeView, KeyInput};
use halfcut_ipc::{
    IpcRequest, IpcResponse, WireImeView, WireKey, decode_request, encode_response, read_frame,
    write_frame,
};

pub struct DaemonConfig {
    pub endpoint: String,
    pub auto_save_delta: Option<PathBuf>,
}

pub struct DaemonCore {
    session: ImeSession,
    active_client_id: Option<u32>,
    last_latency_us: u64,
    auto_save_delta: Option<PathBuf>,
}

impl DaemonCore {
    pub fn new(engine: HalfcutEngine, auto_save_delta: Option<PathBuf>) -> Self {
        Self {
            session: ImeSession::new(engine),
            active_client_id: None,
            last_latency_us: 0,
            auto_save_delta,
        }
    }

    pub fn load_delta(&mut self, path: &Path) -> Result<(), String> {
        let delta = ZbtSessionDelta::load_from_file(path).map_err(|e| e.to_string())?;
        self.session.engine_mut().import_zbt_delta(&delta)
    }

    pub fn save_delta(&self, path: &Path) -> Result<(), String> {
        let delta = self.session.engine().export_zbt_delta();
        delta.save_to_file(path).map_err(|e| e.to_string())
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
        }
    }
}

fn to_ime_key(key: WireKey) -> KeyInput {
    match key {
        WireKey::Char(ch) => KeyInput::Char(ch),
        WireKey::Backspace => KeyInput::Backspace,
        WireKey::Space => KeyInput::Space,
        WireKey::Tab => KeyInput::Tab,
        WireKey::Enter => KeyInput::Enter,
        WireKey::Escape => KeyInput::Escape,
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

fn handle_client(
    mut stream: ServerStream,
    core: Arc<Mutex<DaemonCore>>,
    shutdown: Arc<AtomicBool>,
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
            }
            break;
        }

        if should_shutdown {
            shutdown.store(true, Ordering::Release);
            break;
        }
    }
}

fn serve_loop(
    listener: DaemonListener,
    core: Arc<Mutex<DaemonCore>>,
    shutdown: Arc<AtomicBool>,
) {
    while !shutdown.load(Ordering::Acquire) {
        match listener.accept() {
            Ok(stream) => {
                let core_cloned = Arc::clone(&core);
                let shutdown_cloned = Arc::clone(&shutdown);
                thread::spawn(move || handle_client(stream, core_cloned, shutdown_cloned));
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

pub fn run_server(config: DaemonConfig, engine: HalfcutEngine) -> io::Result<()> {
    let (listener, bound) = DaemonListener::bind(&config.endpoint)?;
    eprintln!("halfcutd listening on {bound}");
    let core = Arc::new(Mutex::new(DaemonCore::new(engine, config.auto_save_delta)));
    let shutdown = Arc::new(AtomicBool::new(false));
    serve_loop(listener, core, shutdown);
    Ok(())
}

pub fn spawn_in_background(
    endpoint: &str,
    engine: HalfcutEngine,
) -> io::Result<(String, thread::JoinHandle<()>)> {
    let (listener, bound) = DaemonListener::bind(endpoint)?;
    let core = Arc::new(Mutex::new(DaemonCore::new(engine, None)));
    let shutdown = Arc::new(AtomicBool::new(false));
    let handle = thread::spawn(move || serve_loop(listener, core, shutdown));
    Ok((bound, handle))
}
