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

const EVT_PONG: u8 = 0x80;
const EVT_CANDIDATE_KEY: u8 = 0x81;
const EVT_TEACH_SUBMIT: u8 = 0x82;
const EVT_TEACH_CANCEL: u8 = 0x83;
const EVT_TEACH_DISMISS: u8 = 0x84;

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
    pub selected_idx: u32,
    pub total_items: u32,
    pub items: Vec<String>,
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
        Self {
            caret,
            active_mode: layout.active_mode,
            compact_mode_only: layout.compact_mode_only,
            selected_idx: layout.selected as u32,
            total_items: total,
            items,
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
        if let Some(p1) = dll_dir.parent() {
            out.push(p1.join("bin").join(exe_name));
            if let Some(p2) = p1.parent() {
                out.push(p2.join("bin").join(exe_name));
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
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpStream};
    use std::path::{Path, PathBuf};
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::{Arc, Mutex, OnceLock, mpsc};
    use std::time::Duration;

    use halfcut_ipc::WireKey;

    use super::{
        CandOverlayPayload, DEFAULT_UI_HOST_ADDR, LAST_UI_HOST_SPAWN_MS, OverlayCmd,
        TeachOverlayPayload, UI_HOST_MAGIC, UI_HOST_SPAWN_COOLDOWN_MS, UiHostEvent,
        decode_hcu1_event, encode_hcu1_frame, now_epoch_ms, resolve_existing_ui_host_binary,
    };
    use crate::candidate_ui::{CandidatePopupLayout, ScreenRect};
    use crate::teach_ui::TeachPopupEvent;
    use crate::win32_theme::win32_dpi::{BOOL, DWORD, HWND, UINT, to_wide_z};

    type HINSTANCE = *mut c_void;
    type HANDLE = *mut c_void;
    type ATOM = u16;
    type WORD = u16;
    type WPARAM = usize;
    type LPARAM = isize;
    type LRESULT = isize;

    pub type CandidateActionCallback = unsafe fn(*mut c_void, WireKey);
    pub type TeachEventCallback = unsafe fn(*mut c_void, TeachPopupEvent);

    const HWND_MESSAGE: HWND = (-3isize) as HWND;
    const GWLP_USERDATA: i32 = -21;
    const WM_APP_UI_HOST_EVENT: UINT = 0x8000 + 0x61;
    const WM_APP_UI_BRIDGE_DESTROY: UINT = 0x8000 + 0x62;
    const CREATE_NO_WINDOW: DWORD = 0x0800_0000;
    const SYNCHRONIZE_ACCESS: DWORD = 0x0010_0000;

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

    #[repr(C)]
    struct STARTUPINFOW {
        cb: DWORD,
        lp_reserved: *mut u16,
        lp_desktop: *mut u16,
        lp_title: *mut u16,
        dw_x: DWORD,
        dw_y: DWORD,
        dw_x_size: DWORD,
        dw_y_size: DWORD,
        dw_x_count_chars: DWORD,
        dw_y_count_chars: DWORD,
        dw_fill_attribute: DWORD,
        dw_flags: DWORD,
        w_show_window: WORD,
        cb_reserved2: WORD,
        lp_reserved2: *mut u8,
        h_std_input: HANDLE,
        h_std_output: HANDLE,
        h_std_error: HANDLE,
    }

    #[repr(C)]
    struct PROCESS_INFORMATION {
        h_process: HANDLE,
        h_thread: HANDLE,
        dw_process_id: DWORD,
        dw_thread_id: DWORD,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> DWORD;
        fn OpenMutexW(
            dw_desired_access: DWORD,
            b_inherit_handle: BOOL,
            lp_name: *const u16,
        ) -> HANDLE;
        fn CreateProcessW(
            lp_application_name: *const u16,
            lp_command_line: *mut u16,
            lp_process_attributes: *const c_void,
            lp_thread_attributes: *const c_void,
            b_inherit_handles: BOOL,
            dw_creation_flags: DWORD,
            lp_environment: *const c_void,
            lp_current_directory: *const u16,
            lp_startup_info: *const STARTUPINFOW,
            lp_process_information: *mut PROCESS_INFORMATION,
        ) -> BOOL;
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
        fn SetWindowLongPtrW(h_wnd: HWND, n_index: i32, dw_new_long: isize) -> isize;
        fn GetWindowLongPtrW(h_wnd: HWND, n_index: i32) -> isize;
        fn PostMessageW(h_wnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> BOOL;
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
        if ui_host_mutex_exists() {
            let addr: SocketAddr = DEFAULT_UI_HOST_ADDR.parse().unwrap();
            if TcpStream::connect_timeout(&addr, Duration::from_millis(45)).is_ok() {
                return;
            }
        }
        spawn_ui_host_process(dll_path);
    }

    fn spawn_ui_host_process(dll_path: Option<&Path>) -> bool {
        let Some(host_exe) = resolve_existing_ui_host_binary(dll_path) else {
            return false;
        };
        let cmd_str = format!("\"{}\"", host_exe.display());
        let mut cmd_wide = to_wide_z(&cmd_str);
        let work_dir_wide: Option<Vec<u16>> = host_exe
            .parent()
            .map(|dir| to_wide_z(&dir.to_string_lossy()));

        let si = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as DWORD,
            lp_reserved: ptr::null_mut(),
            lp_desktop: ptr::null_mut(),
            lp_title: ptr::null_mut(),
            dw_x: 0,
            dw_y: 0,
            dw_x_size: 0,
            dw_y_size: 0,
            dw_x_count_chars: 0,
            dw_y_count_chars: 0,
            dw_fill_attribute: 0,
            dw_flags: 0,
            w_show_window: 0,
            cb_reserved2: 0,
            lp_reserved2: ptr::null_mut(),
            h_std_input: ptr::null_mut(),
            h_std_output: ptr::null_mut(),
            h_std_error: ptr::null_mut(),
        };
        let mut pi = PROCESS_INFORMATION {
            h_process: ptr::null_mut(),
            h_thread: ptr::null_mut(),
            dw_process_id: 0,
            dw_thread_id: 0,
        };
        let cwd_ptr = work_dir_wide.as_ref().map_or(ptr::null(), |v| v.as_ptr());
        let ok = unsafe {
            CreateProcessW(
                ptr::null(),
                cmd_wide.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                CREATE_NO_WINDOW,
                ptr::null(),
                cwd_ptr,
                &si,
                &mut pi,
            )
        };
        if ok != 0 {
            unsafe {
                if !pi.h_thread.is_null() {
                    let _ = CloseHandle(pi.h_thread);
                }
                if !pi.h_process.is_null() {
                    let _ = CloseHandle(pi.h_process);
                }
            }
            true
        } else {
            false
        }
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
        mut stream: TcpStream,
        shared_hwnd: Arc<AtomicIsize>,
        inbox: Arc<Mutex<VecDeque<UiHostEvent>>>,
    ) {
        let _ = stream.set_read_timeout(None);
        let _ = std::thread::Builder::new()
            .name("halfcut-ui-events".to_owned())
            .spawn(move || {
                let mut hdr = [0u8; 8];
                while stream.read_exact(&mut hdr).is_ok() {
                    if hdr[0..4] != UI_HOST_MAGIC {
                        break;
                    }
                    let len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
                    if len == 0 || len > 65_536 {
                        break;
                    }
                    let mut buf = vec![0u8; len];
                    if stream.read_exact(&mut buf).is_err() {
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
        addr: &SocketAddr,
        dll_path: Option<&Path>,
        shared_hwnd: &Arc<AtomicIsize>,
        inbox: &Arc<Mutex<VecDeque<UiHostEvent>>>,
    ) -> Option<TcpStream> {
        let configure = |s: TcpStream| -> Option<TcpStream> {
            let _ = s.set_nodelay(true);
            let _ = s.set_write_timeout(Some(Duration::from_millis(250)));
            if let Ok(reader_clone) = s.try_clone() {
                spawn_reader_for_stream(reader_clone, Arc::clone(shared_hwnd), Arc::clone(inbox));
            }
            Some(s)
        };

        if let Ok(s) = TcpStream::connect_timeout(addr, Duration::from_millis(45)) {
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
            if let Ok(s) = TcpStream::connect_timeout(addr, Duration::from_millis(45)) {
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
                    let addr: SocketAddr = DEFAULT_UI_HOST_ADDR.parse().unwrap();
                    let mut stream_opt: Option<TcpStream> = None;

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
                                    &addr,
                                    dll_path.as_deref(),
                                    &worker_hwnd,
                                    &worker_inbox,
                                );
                            }
                            let mut sent_ok = false;
                            if let Some(ref mut s) = stream_opt
                                && s.write_all(&frame).is_ok()
                            {
                                sent_ok = true;
                            }
                            if !sent_ok {
                                stream_opt = connect_or_launch_ui_host(
                                    &addr,
                                    dll_path.as_deref(),
                                    &worker_hwnd,
                                    &worker_inbox,
                                );
                                if let Some(ref mut s) = stream_opt
                                    && s.write_all(&frame).is_err()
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
            selected_idx: 1,
            total_items: 5,
            items: vec!["日本語".to_owned(), "ニホンゴ".to_owned()],
        }));
        assert_eq!(&cand_frame[0..4], b"HCU1");
        let body_len =
            u32::from_le_bytes([cand_frame[4], cand_frame[5], cand_frame[6], cand_frame[7]])
                as usize;
        assert_eq!(cand_frame.len(), 8 + body_len);
        assert_eq!(cand_frame[8], CMD_SHOW_CANDIDATES);

        assert_eq!(
            decode_hcu1_event(&[EVT_CANDIDATE_KEY, 1]).unwrap(),
            UiHostEvent::CandidateKey(WireKey::ForceJapanese)
        );
        assert_eq!(
            decode_hcu1_event(&[EVT_CANDIDATE_KEY, 2]).unwrap(),
            UiHostEvent::CandidateKey(WireKey::F6)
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
        let dll = Path::new("/opt/halfcut/tsf/0.1.18-deadbeef/halfcut_win_tsf.dll");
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
