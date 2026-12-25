//! Zero-dependency asynchronous IPC bridge (`HCU1` over `127.0.0.1:41920`, `TCP_NODELAY`)
//! connecting `halfcut_win_tsf.dll` to the resident Microsoft WinUI 3 overlay host (`halfcut_ui_host.exe`).
//!
//! - Outbound UI updates (`ShowCandidates`, `HideCandidates`, `ShowTeach`, `HideTeach`) enqueue onto
//!   an in-memory `mpsc` channel in `< 1 µs` on the host application's TSF STA thread, never blocking
//!   application GUI responsiveness.
//! - Inbound WinUI 3 user interactions (clicking candidate rows, clicking mode pills, or submitting /
//!   cancelling the `Ctrl`×2 WinUI 3 `TextBox`) are marshaled back onto the exact TSF STA thread via
//!   a lightweight hidden `HWND_MESSAGE` wake window.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use halfcut_ipc::WireKey;

use crate::candidate_ui::{CandidatePopupLayout, ScreenRect};
use crate::teach_ui::TeachPopupEvent;
use crate::translit::ForcedModeBadge;

pub const UI_HOST_MAGIC: [u8; 4] = *b"HCU1";
pub const DEFAULT_UI_HOST_ADDR: &str = "127.0.0.1:41920";

const CMD_SHOW_CANDIDATES: u8 = 0x01;
const CMD_HIDE_CANDIDATES: u8 = 0x02;
const CMD_SHOW_TEACH: u8 = 0x03;
const CMD_HIDE_TEACH: u8 = 0x04;
const CMD_SHUTDOWN_HOST: u8 = 0x05;
const CMD_PING: u8 = 0x06;
const CMD_AUTH: u8 = 0x07;

const HCU1_EXT_VERSION_V2: u8 = 2;
const HCU1_FLAG_PREDICTION: u8 = 0x01;
const HCU1_FLAG_VERTICAL: u8 = 0x02;

const EVT_PONG: u8 = 0x80;
const EVT_CANDIDATE_KEY: u8 = 0x81;
const EVT_TEACH_SUBMIT: u8 = 0x82;
const EVT_TEACH_CANCEL: u8 = 0x83;
const EVT_TEACH_DISMISS: u8 = 0x84;

/// Resolves the UI host endpoint, preferring `HALFCUT_UI_ENDPOINT` when explicitly set
/// and otherwise defaulting to `halfcut_ipc::default_ui_host_endpoint()` (Named Pipe on Windows).
pub fn resolve_ui_host_endpoint() -> String {
    if let Ok(val) = std::env::var("HALFCUT_UI_ENDPOINT") {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    halfcut_ipc::default_ui_host_endpoint()
}

static LAST_UI_HOST_SPAWN_MS: AtomicU64 = AtomicU64::new(0);
const UI_HOST_SPAWN_COOLDOWN_MS: u64 = 2_500;

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandOverlayPayload {
    pub caret: ScreenRect,
    pub active_mode: ForcedModeBadge,
    pub compact_mode_only: bool,
    /// Global 0-based selected candidate index.
    pub selected_idx: u32,
    pub total_items: u32,
    pub items: Vec<String>,
    pub page_start: u32,
    pub page_size: u8,
    pub annotations: Vec<String>,
    pub is_prediction: bool,
    pub vertical: bool,
}

impl CandOverlayPayload {
    pub fn from_layout(caret: ScreenRect, layout: &CandidatePopupLayout) -> Self {
        let items = if layout.compact_mode_only {
            Vec::new()
        } else if !layout.raw_items.is_empty() {
            layout.raw_items.clone()
        } else {
            layout
                .formatted_rows
                .iter()
                .map(|r| {
                    r.split_once(". ")
                        .map(|(_, rest)| rest.to_owned())
                        .unwrap_or_else(|| r.clone())
                })
                .collect()
        };
        let total = if layout.compact_mode_only {
            0
        } else {
            layout.total_items.max(items.len()) as u32
        };
        let annotations = if layout.compact_mode_only {
            Vec::new()
        } else {
            layout.annotations.clone()
        };
        Self {
            caret,
            active_mode: layout.active_mode,
            compact_mode_only: layout.compact_mode_only,
            selected_idx: layout.selected as u32,
            total_items: total,
            items,
            page_start: layout.page_start,
            page_size: layout.page_size,
            annotations,
            is_prediction: layout.is_prediction,
            vertical: layout.vertical,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeachOverlayPayload {
    pub target_fg_hwnd: u64,
    pub target_focus_hwnd: u64,
    pub caret: ScreenRect,
    pub cand_anchor: Option<(i32, i32, i32, i32)>,
    pub raw_keys: String,
    pub initial_surface: String,
    pub context_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayCmd {
    ShowCandidates(CandOverlayPayload),
    HideCandidates,
    ShowTeach(TeachOverlayPayload),
    HideTeach,
    ShutdownHost,
    Ping,
    Auth([u8; 32]),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiHostEvent {
    Pong,
    CandidateKey(WireKey),
    Teach(TeachPopupEvent),
}

const fn mode_badge_to_u8(mode: ForcedModeBadge) -> u8 {
    match mode {
        ForcedModeBadge::Auto => 0,
        ForcedModeBadge::Hiragana => 1,
        ForcedModeBadge::Katakana => 2,
        ForcedModeBadge::HalfKatakana => 3,
        ForcedModeBadge::FullAscii => 4,
        ForcedModeBadge::HalfAscii => 5,
    }
}

fn put_str(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
}

/// Encodes an [`OverlayCmd`] into a length-prefixed `"HCU1"` frame.
pub fn encode_hcu1_frame(cmd: &OverlayCmd) -> Vec<u8> {
    let mut body = Vec::with_capacity(128);
    match cmd {
        OverlayCmd::ShowCandidates(p) => {
            body.push(CMD_SHOW_CANDIDATES);
            body.extend_from_slice(&p.caret.left.to_le_bytes());
            body.extend_from_slice(&p.caret.top.to_le_bytes());
            body.extend_from_slice(&p.caret.right.to_le_bytes());
            body.extend_from_slice(&p.caret.bottom.to_le_bytes());
            body.push(mode_badge_to_u8(p.active_mode));
            body.push(u8::from(p.compact_mode_only));
            body.extend_from_slice(&p.selected_idx.to_le_bytes());
            body.extend_from_slice(&p.total_items.to_le_bytes());
            let count = p.items.len().min(9);
            body.extend_from_slice(&(count as u32).to_le_bytes());
            for item in p.items.iter().take(count) {
                put_str(&mut body, item);
            }
            // Backward-compatible HCU1 v2 extension block:
            // ext_version: u8 = 2, flags: u8 (bit0=is_prediction, bit1=vertical),
            // page_start: u32 LE, page_size: u8, ann_count: u32 LE, annotations[0..ann_count]
            let mut flags = 0u8;
            if p.is_prediction {
                flags |= HCU1_FLAG_PREDICTION;
            }
            if p.vertical {
                flags |= HCU1_FLAG_VERTICAL;
            }
            body.push(HCU1_EXT_VERSION_V2);
            body.push(flags);
            body.extend_from_slice(&p.page_start.to_le_bytes());
            body.push(p.page_size);
            let ann_count = p.annotations.len().min(count);
            body.extend_from_slice(&(ann_count as u32).to_le_bytes());
            for ann in p.annotations.iter().take(ann_count) {
                put_str(&mut body, ann);
            }
        }
        OverlayCmd::HideCandidates => {
            body.push(CMD_HIDE_CANDIDATES);
        }
        OverlayCmd::ShowTeach(p) => {
            body.push(CMD_SHOW_TEACH);
            body.extend_from_slice(&p.target_fg_hwnd.to_le_bytes());
            body.extend_from_slice(&p.target_focus_hwnd.to_le_bytes());
            body.extend_from_slice(&p.caret.left.to_le_bytes());
            body.extend_from_slice(&p.caret.top.to_le_bytes());
            body.extend_from_slice(&p.caret.right.to_le_bytes());
            body.extend_from_slice(&p.caret.bottom.to_le_bytes());
            if let Some((ax, ay, aw, ah)) = p.cand_anchor {
                body.push(1);
                body.extend_from_slice(&ax.to_le_bytes());
                body.extend_from_slice(&ay.to_le_bytes());
                body.extend_from_slice(&aw.to_le_bytes());
                body.extend_from_slice(&ah.to_le_bytes());
            } else {
                body.push(0);
                body.extend_from_slice(&0i32.to_le_bytes());
                body.extend_from_slice(&0i32.to_le_bytes());
                body.extend_from_slice(&0i32.to_le_bytes());
                body.extend_from_slice(&0i32.to_le_bytes());
            }
            put_str(&mut body, &p.raw_keys);
            put_str(&mut body, &p.initial_surface);
            put_str(&mut body, &p.context_text);
        }
        OverlayCmd::HideTeach => {
            body.push(CMD_HIDE_TEACH);
        }
        OverlayCmd::ShutdownHost => {
            body.push(CMD_SHUTDOWN_HOST);
        }
        OverlayCmd::Ping => {
            body.push(CMD_PING);
        }
        OverlayCmd::Auth(token) => {
            body.push(CMD_AUTH);
            body.extend_from_slice(token);
        }
    }

    let mut frame = Vec::with_capacity(8 + body.len());
    frame.extend_from_slice(&UI_HOST_MAGIC);
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(&body);
    frame
}

/// Decodes a single `"HCU1"` event payload received from `halfcut_ui_host.exe`.
pub fn decode_hcu1_event(payload: &[u8]) -> Result<UiHostEvent, String> {
    let Some(&tag) = payload.first() else {
        return Err("empty HCU1 event payload".to_owned());
    };
    match tag {
        EVT_PONG => Ok(UiHostEvent::Pong),
        EVT_CANDIDATE_KEY => {
            let Some(&code) = payload.get(1) else {
                return Err("truncated EVT_CANDIDATE_KEY".to_owned());
            };
            let key = match code {
                1 => WireKey::ForceJapanese,
                2 => WireKey::F6,
                3 => WireKey::F7,
                4 => WireKey::F8,
                5 => WireKey::F9,
                6 => WireKey::F10,
                0x20 => WireKey::PageUp,
                0x21 => WireKey::PageDown,
                0x22 => WireKey::DeleteHistory,
                100..=108 => WireKey::Select(code - 100),
                other => return Err(format!("unknown candidate action code: {other}")),
            };
            Ok(UiHostEvent::CandidateKey(key))
        }
        EVT_TEACH_SUBMIT => {
            if payload.len() < 5 {
                return Err("truncated EVT_TEACH_SUBMIT length".to_owned());
            }
            let n = u32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]) as usize;
            if payload.len() < 5 + n {
                return Err("truncated EVT_TEACH_SUBMIT string".to_owned());
            }
            let text = std::str::from_utf8(&payload[5..5 + n])
                .map_err(|e| format!("invalid UTF-8 in EVT_TEACH_SUBMIT: {e}"))?
                .to_owned();
            Ok(UiHostEvent::Teach(TeachPopupEvent::Submit(text)))
        }
        EVT_TEACH_CANCEL => Ok(UiHostEvent::Teach(TeachPopupEvent::Cancel)),
        EVT_TEACH_DISMISS => Ok(UiHostEvent::Teach(TeachPopupEvent::Dismiss)),
        other => Err(format!("unknown HCU1 event tag: 0x{other:02X}")),
    }
}

/// Computes ordered candidate paths for `halfcut_ui_host.exe` given the TSF DLL's own path.
pub fn candidate_ui_host_paths(
    dll_path: Option<&Path>,
    env_ui_host_bin: Option<&Path>,
    local_app_data: Option<&Path>,
    program_files: Option<&Path>,
) -> Vec<PathBuf> {
    let exe_name = if cfg!(windows) {
        "halfcut_ui_host.exe"
    } else {
        "halfcut_ui_host"
    };
    let mut out = Vec::new();

    if let Some(explicit) = env_ui_host_bin
        && !explicit.as_os_str().is_empty()
    {
        out.push(explicit.to_path_buf());
    }

    if let Some(dll) = dll_path
        && let Some(dll_dir) = dll.parent()
    {
        out.push(dll_dir.join(exe_name));
        let mut cur = dll_dir;
        for _ in 0..3 {
            if let Some(parent) = cur.parent() {
                out.push(parent.join("bin").join(exe_name));
                cur = parent;
            } else {
                break;
            }
        }
    }

    if let Some(lad) = local_app_data
        && !lad.as_os_str().is_empty()
    {
        out.push(lad.join("halfcut").join("bin").join(exe_name));
    }

    if let Some(pf) = program_files
        && !pf.as_os_str().is_empty()
    {
        out.push(pf.join("halfcut").join("bin").join(exe_name));
    }

    out
}

pub fn resolve_existing_ui_host_binary(dll_path: Option<&Path>) -> Option<PathBuf> {
    let env_bin = std::env::var_os("HALFCUT_UI_HOST_BIN").map(PathBuf::from);
    let local_app = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let prog_files = std::env::var_os("ProgramFiles").map(PathBuf::from);

    candidate_ui_host_paths(
        dll_path,
        env_bin.as_deref(),
        local_app.as_deref(),
        prog_files.as_deref(),
    )
    .into_iter()
    .find(|p| p.is_file())
}

/// Rate-limited background pre-warmer for `halfcut_ui_host.exe` safe to call during `ActivateEx`.
pub fn ensure_ui_host_running_async(dll_path: Option<PathBuf>) {
    let now_ms = now_epoch_ms();
    let prev_ms = LAST_UI_HOST_SPAWN_MS.load(Ordering::Relaxed);
    if prev_ms != 0 && now_ms.saturating_sub(prev_ms) < UI_HOST_SPAWN_COOLDOWN_MS {
        return;
    }
    if LAST_UI_HOST_SPAWN_MS
        .compare_exchange(prev_ms, now_ms, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        return;
    }

    #[cfg(target_os = "windows")]
    {
        let _ = std::thread::Builder::new()
            .name("halfcut-ui-host-watch".to_owned())
            .spawn(move || {
                win32_bridge::spawn_ui_host_if_unreachable(dll_path.as_deref());
            });
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = dll_path;
    }
}

#[cfg(target_os = "windows")]
pub mod win32_bridge {
    use std::collections::VecDeque;
    use std::ffi::c_void;
    use std::io::{self, Read, Write};
    use std::net::{SocketAddr, TcpStream};
    use std::path::{Path, PathBuf};
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::{Arc, Mutex, OnceLock, mpsc};
    use std::time::Duration;

    use halfcut_ipc::WireKey;

    use super::{
        LAST_UI_HOST_SPAWN_MS, OverlayCmd, TeachOverlayPayload, UI_HOST_MAGIC,
        UI_HOST_SPAWN_COOLDOWN_MS, UiHostEvent, decode_hcu1_event, encode_hcu1_frame, now_epoch_ms,
        resolve_existing_ui_host_binary, resolve_ui_host_endpoint, CandOverlayPayload,
    };
    use crate::candidate_ui::{CandidatePopupLayout, ScreenRect};
    use crate::daemon_launcher::win32_spawn::spawn_background_process_safely;
    use crate::teach_ui::TeachPopupEvent;
    use crate::win32_theme::win32_dpi::{BOOL, DWORD, HWND, UINT, to_wide_z};

    type HINSTANCE = *mut c_void;
    type HANDLE = *mut c_void;
    type ATOM = u16;
    type WPARAM = usize;
    type LPARAM = isize;
    type LRESULT = isize;

    pub type CandidateActionCallback = unsafe fn(*mut c_void, WireKey);
    pub type TeachEventCallback = unsafe fn(*mut c_void, TeachPopupEvent);

    const HWND_MESSAGE: HWND = (-3isize) as HWND;
    const GWLP_USERDATA: i32 = -21;
    const WM_APP_UI_HOST_EVENT: UINT = 0x8000 + 0x61;
    const WM_APP_UI_BRIDGE_DESTROY: UINT = 0x8000 + 0x62;
    const SYNCHRONIZE_ACCESS: DWORD = 0x0010_0000;
    const INVALID_HANDLE_VALUE: HANDLE = (-1isize) as HANDLE;
    const GENERIC_READ: DWORD = 0x8000_0000;
    const GENERIC_WRITE: DWORD = 0x4000_0000;
    const OPEN_EXISTING: DWORD = 3;
    const FILE_FLAG_OVERLAPPED: DWORD = 0x4000_0000;
    const ERROR_IO_PENDING: DWORD = 997;
    const ERROR_PIPE_BUSY: DWORD = 231;
    const WAIT_OBJECT_0: DWORD = 0;
    const WAIT_TIMEOUT: DWORD = 0x0000_0102;
    const INFINITE: DWORD = 0xFFFF_FFFF;

    #[repr(C)]
    struct OVERLAPPED {
        internal: usize,
        internal_high: usize,
        offset: DWORD,
        offset_high: DWORD,
        h_event: HANDLE,
    }

    #[repr(C)]
    struct WNDCLASSEXW {
        cb_size: UINT,
        style: UINT,
        lpfn_wnd_proc: unsafe extern "system" fn(HWND, UINT, WPARAM, LPARAM) -> LRESULT,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: HINSTANCE,
        h_icon: *mut c_void,
        h_cursor: *mut c_void,
        hbr_background: *mut c_void,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: *mut c_void,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> DWORD;
        fn OpenMutexW(
            dw_desired_access: DWORD,
            b_inherit_handle: BOOL,
            lp_name: *const u16,
        ) -> HANDLE;
        fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: DWORD,
            dw_share_mode: DWORD,
            lp_security_attributes: *const c_void,
            dw_creation_disposition: DWORD,
            dw_flags_and_attributes: DWORD,
            h_template_file: HANDLE,
        ) -> HANDLE;
        fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: DWORD) -> BOOL;
        fn ReadFile(
            h_file: HANDLE,
            lp_buffer: *mut u8,
            n_number_of_bytes_to_read: DWORD,
            lp_number_of_bytes_read: *mut DWORD,
            lp_overlapped: *mut OVERLAPPED,
        ) -> BOOL;
        fn WriteFile(
            h_file: HANDLE,
            lp_buffer: *const u8,
            n_number_of_bytes_to_write: DWORD,
            lp_number_of_bytes_written: *mut DWORD,
            lp_overlapped: *mut OVERLAPPED,
        ) -> BOOL;
        fn CreateEventW(
            lp_event_attributes: *const c_void,
            b_manual_reset: BOOL,
            b_initial_state: BOOL,
            lp_name: *const u16,
        ) -> HANDLE;
        fn WaitForSingleObject(h_handle: HANDLE, dw_milliseconds: DWORD) -> DWORD;
        fn GetOverlappedResult(
            h_file: HANDLE,
            lp_overlapped: *const OVERLAPPED,
            lp_number_of_bytes_transferred: *mut DWORD,
            b_wait: BOOL,
        ) -> BOOL;
        fn CancelIoEx(h_file: HANDLE, lp_overlapped: *const OVERLAPPED) -> BOOL;
        fn GetLastError() -> DWORD;
        fn CloseHandle(h_object: HANDLE) -> BOOL;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn RegisterClassExW(lpwcx: *const WNDCLASSEXW) -> ATOM;
        fn CreateWindowExW(
            dw_ex_style: DWORD,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: DWORD,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            h_wnd_parent: HWND,
            h_menu: *mut c_void,
            h_instance: HINSTANCE,
            lp_param: *mut c_void,
        ) -> HWND;
        fn DestroyWindow(h_wnd: HWND) -> BOOL;
        fn DefWindowProcW(h_wnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> LRESULT;
        #[cfg_attr(target_pointer_width = "32", link_name = "SetWindowLongW")]
        fn SetWindowLongPtrW(h_wnd: HWND, n_index: i32, dw_new_long: isize) -> isize;
        #[cfg_attr(target_pointer_width = "32", link_name = "GetWindowLongW")]
        fn GetWindowLongPtrW(h_wnd: HWND, n_index: i32) -> isize;
        fn PostMessageW(h_wnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> BOOL;
    }

    struct RawPipeHandle(HANDLE);
    unsafe impl Send for RawPipeHandle {}
    unsafe impl Sync for RawPipeHandle {}

    impl Drop for RawPipeHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    /// Overlapped duplex Named Pipe handle allowing concurrent reader and writer threads.
    #[derive(Clone)]
    struct UiPipeHandle(Arc<RawPipeHandle>);

    impl UiPipeHandle {
        fn normalize_pipe_path(endpoint: &str) -> Option<String> {
            if let Some(rest) = endpoint.strip_prefix("pipe://") {
                if rest.starts_with(r"\\.\pipe\") {
                    Some(rest.to_owned())
                } else {
                    Some(format!(r"\\.\pipe\{}", rest.trim_start_matches('\\')))
                }
            } else if endpoint.starts_with(r"\\.\pipe\") {
                Some(endpoint.to_owned())
            } else {
                None
            }
        }

        fn connect(endpoint: &str, timeout_ms: DWORD) -> io::Result<Self> {
            let pipe_path = Self::normalize_pipe_path(endpoint).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("invalid pipe endpoint: {endpoint}"),
                )
            })?;
            let wide = to_wide_z(&pipe_path);
            let h = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    ptr::null_mut(),
                )
            };
            if h != INVALID_HANDLE_VALUE {
                return Ok(Self(Arc::new(RawPipeHandle(h))));
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_PIPE_BUSY && unsafe { WaitNamedPipeW(wide.as_ptr(), timeout_ms) } != 0 {
                let h2 = unsafe {
                    CreateFileW(
                        wide.as_ptr(),
                        GENERIC_READ | GENERIC_WRITE,
                        0,
                        ptr::null(),
                        OPEN_EXISTING,
                        FILE_FLAG_OVERLAPPED,
                        ptr::null_mut(),
                    )
                };
                if h2 != INVALID_HANDLE_VALUE {
                    return Ok(Self(Arc::new(RawPipeHandle(h2))));
                }
            }
            Err(io::Error::from_raw_os_error(err as i32))
        }

        fn finish_overlapped(
            &self,
            ok: BOOL,
            ov: &mut OVERLAPPED,
            ev: HANDLE,
            wait_ms: DWORD,
        ) -> io::Result<usize> {
            let mut transferred: DWORD = 0;
            if ok != 0 {
                if unsafe { GetOverlappedResult(self.0.0, ov, &mut transferred, 0) } != 0 {
                    return Ok(transferred as usize);
                }
                return Err(io::Error::last_os_error());
            }
            let err = unsafe { GetLastError() };
            if err != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            let wait_res = unsafe { WaitForSingleObject(ev, wait_ms) };
            if wait_res == WAIT_OBJECT_0 {
                if unsafe { GetOverlappedResult(self.0.0, ov, &mut transferred, 0) } != 0 {
                    return Ok(transferred as usize);
                }
                return Err(io::Error::last_os_error());
            }
            unsafe {
                let _ = CancelIoEx(self.0.0, ov);
                let _ = GetOverlappedResult(self.0.0, ov, &mut transferred, 1);
            }
            if wait_res == WAIT_TIMEOUT {
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "UI host pipe timed out",
                ))
            } else {
                Err(io::Error::last_os_error())
            }
        }

        fn write_all_timeout(&self, mut buf: &[u8], wait_ms: DWORD) -> io::Result<()> {
            let ev = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
            if ev.is_null() {
                return Err(io::Error::last_os_error());
            }
            let res = (|| {
                while !buf.is_empty() {
                    let mut ov = OVERLAPPED {
                        internal: 0,
                        internal_high: 0,
                        offset: 0,
                        offset_high: 0,
                        h_event: ev,
                    };
                    let mut written: DWORD = 0;
                    let chunk = buf.len().min(DWORD::MAX as usize) as DWORD;
                    let ok =
                        unsafe { WriteFile(self.0.0, buf.as_ptr(), chunk, &mut written, &mut ov) };
                    let n = self.finish_overlapped(ok, &mut ov, ev, wait_ms)?;
                    if n == 0 {
                        return Err(io::Error::new(io::ErrorKind::WriteZero, "pipe write zero"));
                    }
                    buf = &buf[n..];
                }
                Ok(())
            })();
            unsafe {
                let _ = CloseHandle(ev);
            }
            res
        }

        fn read_exact_blocking(&self, buf: &mut [u8]) -> io::Result<()> {
            let ev = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
            if ev.is_null() {
                return Err(io::Error::last_os_error());
            }
            let res = (|| {
                let mut offset = 0usize;
                while offset < buf.len() {
                    let slice = &mut buf[offset..];
                    let mut ov = OVERLAPPED {
                        internal: 0,
                        internal_high: 0,
                        offset: 0,
                        offset_high: 0,
                        h_event: ev,
                    };
                    let mut read_n: DWORD = 0;
                    let chunk = slice.len().min(DWORD::MAX as usize) as DWORD;
                    let ok = unsafe {
                        ReadFile(self.0.0, slice.as_mut_ptr(), chunk, &mut read_n, &mut ov)
                    };
                    let n = self.finish_overlapped(ok, &mut ov, ev, INFINITE)?;
                    if n == 0 {
                        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "pipe EOF"));
                    }
                    offset += n;
                }
                Ok(())
            })();
            unsafe {
                let _ = CloseHandle(ev);
            }
            res
        }
    }

    enum UiStream {
        Pipe(UiPipeHandle),
        Tcp(TcpStream),
    }

    impl UiStream {
        fn connect(endpoint: &str) -> Option<Self> {
            if endpoint.starts_with("pipe://") || endpoint.starts_with(r"\\.\pipe\") {
                UiPipeHandle::connect(endpoint, 45).ok().map(UiStream::Pipe)
            } else {
                let addr_str = endpoint.strip_prefix("tcp://").unwrap_or(endpoint);
                let addr: SocketAddr = addr_str.parse().ok()?;
                let s = TcpStream::connect_timeout(&addr, Duration::from_millis(45)).ok()?;
                let _ = s.set_nodelay(true);
                let _ = s.set_write_timeout(Some(Duration::from_millis(250)));
                Some(UiStream::Tcp(s))
            }
        }

        fn send_all(&mut self, data: &[u8]) -> io::Result<()> {
            match self {
                UiStream::Pipe(p) => p.write_all_timeout(data, 250),
                UiStream::Tcp(t) => t.write_all(data),
            }
        }

        fn try_clone_reader(&self) -> Option<UiReader> {
            match self {
                UiStream::Pipe(p) => Some(UiReader::Pipe(p.clone())),
                UiStream::Tcp(t) => {
                    let c = t.try_clone().ok()?;
                    let _ = c.set_read_timeout(None);
                    Some(UiReader::Tcp(c))
                }
            }
        }
    }

    enum UiReader {
        Pipe(UiPipeHandle),
        Tcp(TcpStream),
    }

    impl UiReader {
        fn read_exact_blocking(&mut self, buf: &mut [u8]) -> io::Result<()> {
            match self {
                UiReader::Pipe(p) => p.read_exact_blocking(buf),
                UiReader::Tcp(t) => t.read_exact(buf),
            }
        }
    }

    fn ui_host_mutex_exists() -> bool {
        static NAME: OnceLock<Vec<u16>> = OnceLock::new();
        let wide = NAME.get_or_init(|| to_wide_z("Local\\HalfcutWinUI3UiHostMutex"));
        let h = unsafe { OpenMutexW(SYNCHRONIZE_ACCESS, 0, wide.as_ptr()) };
        if !h.is_null() {
            unsafe {
                let _ = CloseHandle(h);
            }
            true
        } else {
            false
        }
    }

    pub fn spawn_ui_host_if_unreachable(dll_path: Option<&Path>) {
        let endpoint = resolve_ui_host_endpoint();
        if ui_host_mutex_exists() && UiStream::connect(&endpoint).is_some() {
            return;
        }
        spawn_ui_host_process(dll_path);
    }

    fn spawn_ui_host_process(dll_path: Option<&Path>) -> bool {
        let Some(host_exe) = resolve_existing_ui_host_binary(dll_path) else {
            return false;
        };
        spawn_background_process_safely(&host_exe, "", host_exe.parent())
    }

    struct OverlayMsgState {
        inbox: Arc<Mutex<VecDeque<UiHostEvent>>>,
        cb_ctx: *mut c_void,
        on_cand: CandidateActionCallback,
        on_teach: TeachEventCallback,
    }

    static MSG_CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

    fn msg_class_name_wide() -> &'static [u16] {
        static NAME: OnceLock<Vec<u16>> = OnceLock::new();
        NAME.get_or_init(|| to_wide_z(concat!("HalfcutWinUiBridgeMsg_", env!("CARGO_PKG_VERSION"))))
    }

    fn ensure_msg_class_registered(hinst: HINSTANCE) {
        if MSG_CLASS_REGISTERED.load(Ordering::Acquire) {
            return;
        }
        let wc = WNDCLASSEXW {
            cb_size: std::mem::size_of::<WNDCLASSEXW>() as UINT,
            style: 0,
            lpfn_wnd_proc: bridge_msg_wnd_proc,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: ptr::null_mut(),
            h_cursor: ptr::null_mut(),
            hbr_background: ptr::null_mut(),
            lpsz_menu_name: ptr::null(),
            lpsz_class_name: msg_class_name_wide().as_ptr(),
            h_icon_sm: ptr::null_mut(),
        };
        if unsafe { RegisterClassExW(&wc) } != 0 {
            MSG_CLASS_REGISTERED.store(true, Ordering::Release);
        }
    }

    unsafe extern "system" fn bridge_msg_wnd_proc(
        hwnd: HWND,
        msg: UINT,
        w_param: WPARAM,
        l_param: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_APP_UI_HOST_EVENT => {
                let state_ptr =
                    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut OverlayMsgState };
                if !state_ptr.is_null() {
                    let st = unsafe { &*state_ptr };
                    let mut drained = Vec::new();
                    if let Ok(mut q) = st.inbox.lock() {
                        drained.extend(q.drain(..));
                    }
                    for ev in drained {
                        match ev {
                            UiHostEvent::CandidateKey(key) => unsafe {
                                (st.on_cand)(st.cb_ctx, key);
                            },
                            UiHostEvent::Teach(tev) => unsafe {
                                (st.on_teach)(st.cb_ctx, tev);
                            },
                            UiHostEvent::Pong => {}
                        }
                    }
                }
                0
            }
            WM_APP_UI_BRIDGE_DESTROY => {
                let state_ptr =
                    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut OverlayMsgState };
                if !state_ptr.is_null() {
                    unsafe {
                        drop(Box::from_raw(state_ptr));
                    }
                }
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) },
        }
    }

    enum WorkerMsg {
        Send(OverlayCmd),
        Terminate,
    }

    fn spawn_reader_for_stream(
        mut reader: UiReader,
        shared_hwnd: Arc<AtomicIsize>,
        inbox: Arc<Mutex<VecDeque<UiHostEvent>>>,
    ) {
        let _ = std::thread::Builder::new()
            .name("halfcut-ui-events".to_owned())
            .spawn(move || {
                let mut hdr = [0u8; 8];
                while reader.read_exact_blocking(&mut hdr).is_ok() {
                    if hdr[0..4] != UI_HOST_MAGIC {
                        break;
                    }
                    let len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
                    if len == 0 || len > 65_536 {
                        break;
                    }
                    let mut buf = vec![0u8; len];
                    if reader.read_exact_blocking(&mut buf).is_err() {
                        break;
                    }
                    if let Ok(ev) = decode_hcu1_event(&buf) {
                        let target_hwnd = shared_hwnd.load(Ordering::Acquire);
                        if target_hwnd == 0 {
                            break;
                        }
                        if let Ok(mut q) = inbox.lock() {
                            q.push_back(ev);
                        }
                        unsafe {
                            let _ = PostMessageW(target_hwnd as HWND, WM_APP_UI_HOST_EVENT, 0, 0);
                        }
                    }
                }
            });
    }

    fn connect_or_launch_ui_host(
        endpoint: &str,
        dll_path: Option<&Path>,
        shared_hwnd: &Arc<AtomicIsize>,
        inbox: &Arc<Mutex<VecDeque<UiHostEvent>>>,
    ) -> Option<UiStream> {
        let configure = |mut s: UiStream| -> Option<UiStream> {
            if let Ok(token) = halfcut_ipc::load_auth_token() {
                let auth_frame = encode_hcu1_frame(&OverlayCmd::Auth(token));
                if s.send_all(&auth_frame).is_err() {
                    return None;
                }
            }
            if let Some(reader) = s.try_clone_reader() {
                spawn_reader_for_stream(reader, Arc::clone(shared_hwnd), Arc::clone(inbox));
            }
            Some(s)
        };

        if let Some(s) = UiStream::connect(endpoint) {
            return configure(s);
        }

        let now_ms = now_epoch_ms();
        let prev_ms = LAST_UI_HOST_SPAWN_MS.load(Ordering::Relaxed);
        if prev_ms == 0 || now_ms.saturating_sub(prev_ms) >= UI_HOST_SPAWN_COOLDOWN_MS {
            let _ = LAST_UI_HOST_SPAWN_MS.compare_exchange(
                prev_ms,
                now_ms,
                Ordering::AcqRel,
                Ordering::Relaxed,
            );
            let _ = spawn_ui_host_process(dll_path);
        }

        for _ in 0..30 {
            if shared_hwnd.load(Ordering::Acquire) == 0 {
                return None;
            }
            std::thread::sleep(Duration::from_millis(40));
            if let Some(s) = UiStream::connect(endpoint) {
                return configure(s);
            }
        }
        None
    }

    fn push_coalesced_msg(msg: WorkerMsg, out: &mut Vec<OverlayCmd>, terminated: &mut bool) {
        match msg {
            WorkerMsg::Terminate => {
                *terminated = true;
            }
            WorkerMsg::Send(cmd) => {
                if matches!(
                    cmd,
                    OverlayCmd::ShowCandidates(_) | OverlayCmd::HideCandidates
                ) && matches!(
                    out.last(),
                    Some(OverlayCmd::ShowCandidates(_) | OverlayCmd::HideCandidates)
                ) {
                    *out.last_mut().unwrap() = cmd;
                } else {
                    out.push(cmd);
                }
            }
        }
    }

    fn coalesce_batch(first: WorkerMsg, rx: &mpsc::Receiver<WorkerMsg>) -> (Vec<OverlayCmd>, bool) {
        let mut out = Vec::with_capacity(4);
        let mut terminated = false;

        push_coalesced_msg(first, &mut out, &mut terminated);
        while !terminated {
            match rx.try_recv() {
                Ok(next) => push_coalesced_msg(next, &mut out, &mut terminated),
                Err(_) => break,
            }
        }
        (out, terminated)
    }

    pub struct WinUiOverlayBridge {
        msg_hwnd: HWND,
        owner_thread_id: DWORD,
        shared_hwnd: Arc<AtomicIsize>,
        worker_tx: mpsc::Sender<WorkerMsg>,
    }

    impl WinUiOverlayBridge {
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        pub fn new(
            hinst: HINSTANCE,
            dll_path: Option<PathBuf>,
            on_cand: CandidateActionCallback,
            on_teach: TeachEventCallback,
            cb_ctx: *mut c_void,
        ) -> Self {
            ensure_msg_class_registered(hinst);
            let owner_thread_id = unsafe { GetCurrentThreadId() };
            let inbox = Arc::new(Mutex::new(VecDeque::new()));
            let state_box = Box::new(OverlayMsgState {
                inbox: Arc::clone(&inbox),
                cb_ctx,
                on_cand,
                on_teach,
            });
            let empty = [0u16; 1];
            let msg_hwnd = unsafe {
                CreateWindowExW(
                    0,
                    msg_class_name_wide().as_ptr(),
                    empty.as_ptr(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    ptr::null_mut(),
                    hinst,
                    ptr::null_mut(),
                )
            };
            let state_raw = Box::into_raw(state_box);
            if !msg_hwnd.is_null() {
                unsafe {
                    SetWindowLongPtrW(msg_hwnd, GWLP_USERDATA, state_raw as isize);
                }
            } else {
                unsafe {
                    drop(Box::from_raw(state_raw));
                }
            }

            let shared_hwnd = Arc::new(AtomicIsize::new(msg_hwnd as isize));
            let (worker_tx, worker_rx) = mpsc::channel::<WorkerMsg>();
            let worker_hwnd = Arc::clone(&shared_hwnd);
            let worker_inbox = Arc::clone(&inbox);

            let _ = std::thread::Builder::new()
                .name("halfcut-ui-bridge".to_owned())
                .spawn(move || {
                    let endpoint = resolve_ui_host_endpoint();
                    let mut stream_opt: Option<UiStream> = None;

                    while let Ok(first) = worker_rx.recv() {
                        let (cmds, terminate) = coalesce_batch(first, &worker_rx);
                        for cmd in cmds {
                            let frame = encode_hcu1_frame(&cmd);
                            if stream_opt.is_none() {
                                // Skip launching halfcut_ui_host just to hide an already-hidden window!
                                if matches!(cmd, OverlayCmd::HideCandidates | OverlayCmd::HideTeach)
                                    && !ui_host_mutex_exists()
                                {
                                    continue;
                                }
                                stream_opt = connect_or_launch_ui_host(
                                    &endpoint,
                                    dll_path.as_deref(),
                                    &worker_hwnd,
                                    &worker_inbox,
                                );
                            }
                            let mut sent_ok = false;
                            if let Some(ref mut s) = stream_opt
                                && s.send_all(&frame).is_ok()
                            {
                                sent_ok = true;
                            }
                            if !sent_ok {
                                stream_opt = connect_or_launch_ui_host(
                                    &endpoint,
                                    dll_path.as_deref(),
                                    &worker_hwnd,
                                    &worker_inbox,
                                );
                                if let Some(ref mut s) = stream_opt
                                    && s.send_all(&frame).is_err()
                                {
                                    stream_opt = None;
                                }
                            }
                        }
                        if terminate {
                            break;
                        }
                    }
                });

            Self {
                msg_hwnd,
                owner_thread_id,
                shared_hwnd,
                worker_tx,
            }
        }

        pub fn show_candidates(&self, caret: ScreenRect, layout: &CandidatePopupLayout) {
            let payload = CandOverlayPayload::from_layout(caret, layout);
            let _ = self
                .worker_tx
                .send(WorkerMsg::Send(OverlayCmd::ShowCandidates(payload)));
        }

        pub fn hide_candidates(&self) {
            let _ = self
                .worker_tx
                .send(WorkerMsg::Send(OverlayCmd::HideCandidates));
        }

        pub fn show_teach(&self, payload: TeachOverlayPayload) {
            let _ = self
                .worker_tx
                .send(WorkerMsg::Send(OverlayCmd::ShowTeach(payload)));
        }

        pub fn hide_teach(&self) {
            let _ = self.worker_tx.send(WorkerMsg::Send(OverlayCmd::HideTeach));
        }

        pub fn hide_all(&self) {
            let _ = self
                .worker_tx
                .send(WorkerMsg::Send(OverlayCmd::HideCandidates));
            let _ = self.worker_tx.send(WorkerMsg::Send(OverlayCmd::HideTeach));
        }
    }

    impl Drop for WinUiOverlayBridge {
        fn drop(&mut self) {
            self.shared_hwnd.store(0, Ordering::Release);
            let _ = self.worker_tx.send(WorkerMsg::Terminate);
            if !self.msg_hwnd.is_null() {
                let cur_tid = unsafe { GetCurrentThreadId() };
                if cur_tid == self.owner_thread_id {
                    let state_ptr = unsafe {
                        SetWindowLongPtrW(self.msg_hwnd, GWLP_USERDATA, 0) as *mut OverlayMsgState
                    };
                    if !state_ptr.is_null() {
                        unsafe {
                            drop(Box::from_raw(state_ptr));
                        }
                    }
                    unsafe {
                        let _ = DestroyWindow(self.msg_hwnd);
                    }
                } else {
                    unsafe {
                        let _ = PostMessageW(self.msg_hwnd, WM_APP_UI_BRIDGE_DESTROY, 0, 0);
                    }
                }
                self.msg_hwnd = ptr::null_mut();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hcu1_codec_encodes_commands_and_decodes_events_cleanly() {
        let cand_frame = encode_hcu1_frame(&OverlayCmd::ShowCandidates(CandOverlayPayload {
            caret: ScreenRect::new(100, 200, 102, 224),
            active_mode: ForcedModeBadge::Katakana,
            compact_mode_only: false,
            selected_idx: 10,
            total_items: 12,
            items: vec!["日本語".to_owned(), "ニホンゴ".to_owned()],
            page_start: 9,
            page_size: 9,
            annotations: vec!["[名詞]".to_owned(), "[カタカナ]".to_owned()],
            is_prediction: true,
            vertical: true,
        }));
        assert_eq!(&cand_frame[0..4], b"HCU1");
        let body_len =
            u32::from_le_bytes([cand_frame[4], cand_frame[5], cand_frame[6], cand_frame[7]])
                as usize;
        assert_eq!(cand_frame.len(), 8 + body_len);
        let body = &cand_frame[8..];
        assert_eq!(body[0], CMD_SHOW_CANDIDATES);
        // Walk past v1 fields to verify exact HCU1 v2 extension layout:
        // 1 (op) + 16 (caret) + 1 (mode) + 1 (compact) + 4 (sel) + 4 (total) + 4 (count) = 31
        let mut off = 31usize;
        let count = u32::from_le_bytes([body[27], body[28], body[29], body[30]]) as usize;
        assert_eq!(count, 2);
        for _ in 0..count {
            let n = u32::from_le_bytes([body[off], body[off + 1], body[off + 2], body[off + 3]])
                as usize;
            off += 4 + n;
        }
        assert_eq!(body[off], 2); // ext_version = 2
        assert_eq!(body[off + 1], 0x03); // bit0=is_prediction | bit1=vertical
        assert_eq!(
            u32::from_le_bytes([body[off + 2], body[off + 3], body[off + 4], body[off + 5]]),
            9
        ); // page_start
        assert_eq!(body[off + 6], 9); // page_size
        let ann_count =
            u32::from_le_bytes([body[off + 7], body[off + 8], body[off + 9], body[off + 10]])
                as usize;
        assert_eq!(ann_count, 2);
        off += 11;
        let ann0_len =
            u32::from_le_bytes([body[off], body[off + 1], body[off + 2], body[off + 3]]) as usize;
        assert_eq!(&body[off + 4..off + 4 + ann0_len], "[名詞]".as_bytes());

        // CMD_AUTH frame
        let auth_frame = encode_hcu1_frame(&OverlayCmd::Auth([0x5A; 32]));
        assert_eq!(&auth_frame[0..4], b"HCU1");
        assert_eq!(auth_frame[8], CMD_AUTH);
        assert_eq!(&auth_frame[9..41], &[0x5A; 32]);
        assert_eq!(auth_frame.len(), 41);

        assert_eq!(
            decode_hcu1_event(&[EVT_CANDIDATE_KEY, 1]).unwrap(),
            UiHostEvent::CandidateKey(WireKey::ForceJapanese)
        );
        assert_eq!(
            decode_hcu1_event(&[EVT_CANDIDATE_KEY, 2]).unwrap(),
            UiHostEvent::CandidateKey(WireKey::F6)
        );
        assert_eq!(
            decode_hcu1_event(&[EVT_CANDIDATE_KEY, 0x20]).unwrap(),
            UiHostEvent::CandidateKey(WireKey::PageUp)
        );
        assert_eq!(
            decode_hcu1_event(&[EVT_CANDIDATE_KEY, 0x21]).unwrap(),
            UiHostEvent::CandidateKey(WireKey::PageDown)
        );
        assert_eq!(
            decode_hcu1_event(&[EVT_CANDIDATE_KEY, 0x22]).unwrap(),
            UiHostEvent::CandidateKey(WireKey::DeleteHistory)
        );
        assert_eq!(
            decode_hcu1_event(&[EVT_CANDIDATE_KEY, 102]).unwrap(),
            UiHostEvent::CandidateKey(WireKey::Select(2))
        );

        let mut submit_ev = vec![EVT_TEACH_SUBMIT];
        put_str(&mut submit_ev, "Galois");
        assert_eq!(
            decode_hcu1_event(&submit_ev).unwrap(),
            UiHostEvent::Teach(TeachPopupEvent::Submit("Galois".to_owned()))
        );
        assert_eq!(
            decode_hcu1_event(&[EVT_TEACH_CANCEL]).unwrap(),
            UiHostEvent::Teach(TeachPopupEvent::Cancel)
        );
        assert_eq!(
            decode_hcu1_event(&[EVT_TEACH_DISMISS]).unwrap(),
            UiHostEvent::Teach(TeachPopupEvent::Dismiss)
        );
    }

    #[test]
    fn ui_host_path_discovery_resolves_side_by_side_tsf_slot() {
        let dll = Path::new("/opt/halfcut/tsf/0.1.20-deadbeef/x64/halfcut_win_tsf.dll");
        let paths = candidate_ui_host_paths(
            Some(dll),
            None,
            Some(Path::new("/home/user/AppData/Local")),
            Some(Path::new("/opt/ProgramFiles")),
        );
        let exe = if cfg!(windows) {
            "halfcut_ui_host.exe"
        } else {
            "halfcut_ui_host"
        };
        assert!(
            paths
                .iter()
                .any(|p| p == &Path::new("/opt/halfcut/bin").join(exe))
        );
    }
}
