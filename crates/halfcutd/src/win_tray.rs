#![allow(unsafe_code)]
#![allow(clippy::upper_case_acronyms)]

//! Zero-dependency Win32 System Tray (`Shell_NotifyIconW`) controller for `halfcutd.exe`.
//!
//! Runs a hidden top-level `WS_POPUP | WS_EX_TOOLWINDOW` message window so `halfcutd.exe` runs
//! silently without any console or taskbar entry while receiving `TaskbarCreated` (automatic icon
//! recovery on `explorer.exe` restart) and `WM_ENDSESSION` (graceful ZBT flush on logoff).
//! Left-clicking OR right-clicking the tray icon launches or activates the genuine Microsoft
//! WinUI 3 / Windows App SDK Settings application (`halfcut_settings.exe`).

use std::ffi::c_void;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::ptr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::Duration;

use halfcut_ipc::{WinNamedPipeStream, default_ui_host_endpoint, load_auth_token};
use halfcutd::RunningDaemon;
use halfcutd::tray_assets::{encode_utf16_fixed, render_halfcut_icon_bgra};

type BOOL = i32;
type UINT = u32;
type DWORD = u32;
type ATOM = u16;
type WPARAM = usize;
type LPARAM = isize;
type LRESULT = isize;
type HANDLE = *mut c_void;
type HMODULE = *mut c_void;
type HINSTANCE = *mut c_void;
type HWND = *mut c_void;
type HDC = *mut c_void;
type HICON = *mut c_void;
type HCURSOR = *mut c_void;
type HBRUSH = *mut c_void;
type HMENU = *mut c_void;
type HBITMAP = *mut c_void;
type HGDIOBJ = *mut c_void;

const ATTACH_PARENT_PROCESS: DWORD = 0xFFFF_FFFF;
const ASFW_ANY: DWORD = 0xFFFF_FFFF;
const SYNCHRONIZE_ACCESS: DWORD = 0x0010_0000;
const STD_ERROR_HANDLE: DWORD = 0xFFFF_FFF4; // (DWORD)-12
const INVALID_HANDLE_VALUE_ISIZE: isize = -1;

const WS_POPUP: DWORD = 0x8000_0000;
const WS_EX_TOOLWINDOW: DWORD = 0x0000_0080;

const WM_DESTROY: UINT = 0x0002;
const WM_CLOSE: UINT = 0x0010;
const WM_QUERYENDSESSION: UINT = 0x0011;
const WM_ENDSESSION: UINT = 0x0016;
const WM_CONTEXTMENU: UINT = 0x007B;
const WM_COMMAND: UINT = 0x0111;
const WM_TIMER: UINT = 0x0113;
const WM_LBUTTONUP: UINT = 0x0202;
const WM_RBUTTONUP: UINT = 0x0205;
const WM_USER: UINT = 0x0400;
const NIN_SELECT: UINT = WM_USER;
const NIN_KEYSELECT: UINT = WM_USER + 1;
const WM_APP: UINT = 0x8000;
const WM_TRAY_CALLBACK: UINT = WM_APP + 0x19;
const WM_TRAY_WAKE_SHUTDOWN: UINT = WM_APP + 0x1A;
pub const WM_TRAY_OPEN_SETTINGS: UINT = WM_APP + 0x1B;
const WM_WINUI_ACTIVATE: UINT = WM_APP + 1;

const MF_STRING: UINT = 0x0000_0000;
const MF_GRAYED: UINT = 0x0000_0001;
const MF_DISABLED: UINT = 0x0000_0002;
const MF_CHECKED: UINT = 0x0000_0008;
const MF_SEPARATOR: UINT = 0x0000_0800;

const TPM_RIGHTBUTTON: UINT = 0x0002;
const TPM_BOTTOMALIGN: UINT = 0x0020;

const IDM_STATUS_HEADER: usize = 1000;
const IDM_OPEN_SETTINGS: usize = 1001;
const IDM_TOGGLE_INCOGNITO: usize = 1002;
const IDM_EXIT: usize = 1003;

const TIME_ZONE_ID_STANDARD: DWORD = 1;
const TIME_ZONE_ID_DAYLIGHT: DWORD = 2;
const TIME_ZONE_ID_INVALID: DWORD = 0xFFFF_FFFF;

const GWLP_USERDATA: i32 = -21;
const MSGFLT_ALLOW: DWORD = 1;

const SM_CXSMICON: i32 = 49;
const BI_RGB: DWORD = 0;
const DIB_RGB_COLORS: UINT = 0;
const IDI_APPLICATION_MAKEINTRESOURCE: *const u16 = 32512usize as *const u16;

const NIM_ADD: DWORD = 0x0000_0000;
const NIM_MODIFY: DWORD = 0x0000_0001;
const NIM_DELETE: DWORD = 0x0000_0002;

const NIF_MESSAGE: UINT = 0x0000_0001;
const NIF_ICON: UINT = 0x0000_0002;
const NIF_TIP: UINT = 0x0000_0004;

const TRAY_ICON_UID: UINT = 1;
const TIMER_ID_SHUTDOWN_POLL: usize = 1;
const SHUTDOWN_POLL_INTERVAL_MS: UINT = 200;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct POINT {
    x: i32,
    y: i32,
}

#[repr(C)]
struct MSG {
    hwnd: HWND,
    message: UINT,
    w_param: WPARAM,
    l_param: LPARAM,
    time: DWORD,
    pt: POINT,
}

#[repr(C)]
struct WNDCLASSEXW {
    cb_size: UINT,
    style: UINT,
    lpfn_wnd_proc: unsafe extern "system" fn(HWND, UINT, WPARAM, LPARAM) -> LRESULT,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: HINSTANCE,
    h_icon: HICON,
    h_cursor: HCURSOR,
    hbr_background: HBRUSH,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
    h_icon_sm: HICON,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct GUID {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

#[repr(C)]
struct NOTIFYICONDATAW {
    cb_size: DWORD,
    h_wnd: HWND,
    u_id: UINT,
    u_flags: UINT,
    u_callback_message: UINT,
    h_icon: HICON,
    sz_tip: [u16; 128],
    dw_state: DWORD,
    dw_state_mask: DWORD,
    sz_info: [u16; 256],
    u_timeout_or_version: UINT,
    sz_info_title: [u16; 64],
    dw_info_flags: DWORD,
    guid_item: GUID,
    h_balloon_icon: HICON,
}

#[repr(C)]
struct ICONINFO {
    f_icon: BOOL,
    x_hotspot: DWORD,
    y_hotspot: DWORD,
    hbm_mask: HBITMAP,
    hbm_color: HBITMAP,
}

#[repr(C)]
struct BITMAPINFOHEADER {
    bi_size: DWORD,
    bi_width: i32,
    bi_height: i32,
    bi_planes: u16,
    bi_bit_count: u16,
    bi_compression: DWORD,
    bi_size_image: DWORD,
    bi_x_pels_per_meter: i32,
    bi_y_pels_per_meter: i32,
    bi_clr_used: DWORD,
    bi_clr_important: DWORD,
}

#[repr(C)]
struct BITMAPINFO {
    bmi_header: BITMAPINFOHEADER,
    bmi_colors: [u32; 1],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SYSTEMTIME {
    w_year: u16,
    w_month: u16,
    w_day_of_week: u16,
    w_day: u16,
    w_hour: u16,
    w_minute: u16,
    w_second: u16,
    w_milliseconds: u16,
}

#[repr(C)]
struct TIME_ZONE_INFORMATION {
    bias: i32,
    standard_name: [u16; 32],
    standard_date: SYSTEMTIME,
    standard_bias: i32,
    daylight_name: [u16; 32],
    daylight_date: SYSTEMTIME,
    daylight_bias: i32,
}

const _: () = {
    assert!(std::mem::size_of::<SYSTEMTIME>() == 16);
    assert!(std::mem::size_of::<TIME_ZONE_INFORMATION>() == 172);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<MSG>() == 48);
    assert!(std::mem::size_of::<ICONINFO>() == 32);
    assert!(std::mem::size_of::<BITMAPINFOHEADER>() == 40);
    assert!(std::mem::size_of::<NOTIFYICONDATAW>() == 976);
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(lp_module_name: *const u16) -> HMODULE;
    fn GetStdHandle(n_std_handle: DWORD) -> HANDLE;
    fn AttachConsole(dw_process_id: DWORD) -> BOOL;
    fn OpenMutexW(dw_desired_access: DWORD, b_inherit_handle: BOOL, lp_name: *const u16) -> HANDLE;
    fn CloseHandle(h_object: HANDLE) -> BOOL;
    fn GetTimeZoneInformation(lp_time_zone_information: *mut TIME_ZONE_INFORMATION) -> DWORD;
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
        h_menu: HMENU,
        h_instance: HINSTANCE,
        lp_param: *mut c_void,
    ) -> HWND;
    fn FindWindowW(lp_class_name: *const u16, lp_window_name: *const u16) -> HWND;
    fn AllowSetForegroundWindow(dw_process_id: DWORD) -> BOOL;
    fn DestroyWindow(h_wnd: HWND) -> BOOL;
    fn DefWindowProcW(h_wnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> LRESULT;
    fn GetMessageW(
        lp_msg: *mut MSG,
        h_wnd: HWND,
        w_msg_filter_min: UINT,
        w_msg_filter_max: UINT,
    ) -> BOOL;
    fn TranslateMessage(lp_msg: *const MSG) -> BOOL;
    fn DispatchMessageW(lp_msg: *const MSG) -> LRESULT;
    fn PostMessageW(h_wnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> BOOL;
    fn PostQuitMessage(n_exit_code: i32);
    fn RegisterWindowMessageW(lp_string: *const u16) -> UINT;
    fn ChangeWindowMessageFilterEx(
        h_wnd: HWND,
        message: UINT,
        action: DWORD,
        p_change_filter_struct: *mut c_void,
    ) -> BOOL;
    fn SetWindowLongPtrW(h_wnd: HWND, n_index: i32, dw_new_long: isize) -> isize;
    fn GetWindowLongPtrW(h_wnd: HWND, n_index: i32) -> isize;
    fn SetTimer(
        h_wnd: HWND,
        n_id_event: usize,
        u_elapse: UINT,
        lp_timer_func: *const c_void,
    ) -> usize;
    fn KillTimer(h_wnd: HWND, u_id_event: usize) -> BOOL;
    fn GetSystemMetrics(n_index: i32) -> i32;
    fn CreateIconIndirect(piconinfo: *const ICONINFO) -> HICON;
    fn DestroyIcon(h_icon: HICON) -> BOOL;
    fn LoadIconW(h_instance: HINSTANCE, lp_icon_name: *const u16) -> HICON;
    fn CreatePopupMenu() -> HMENU;
    fn AppendMenuW(
        h_menu: HMENU,
        u_flags: UINT,
        u_id_new_item: usize,
        lp_new_item: *const u16,
    ) -> BOOL;
    fn TrackPopupMenu(
        h_menu: HMENU,
        u_flags: UINT,
        x: i32,
        y: i32,
        n_reserved: i32,
        h_wnd: HWND,
        prc_rect: *const c_void,
    ) -> BOOL;
    fn DestroyMenu(h_menu: HMENU) -> BOOL;
    fn SetForegroundWindow(h_wnd: HWND) -> BOOL;
    fn GetCursorPos(lp_point: *mut POINT) -> BOOL;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateDIBSection(
        hdc: HDC,
        pbmi: *const BITMAPINFO,
        usage: UINT,
        ppv_bits: *mut *mut c_void,
        h_section: HANDLE,
        offset: DWORD,
    ) -> HBITMAP;
    fn CreateBitmap(
        n_width: i32,
        n_height: i32,
        n_planes: UINT,
        n_bit_count: UINT,
        lp_bits: *const c_void,
    ) -> HBITMAP;
    fn DeleteObject(ho: HGDIOBJ) -> BOOL;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn Shell_NotifyIconW(dw_message: DWORD, lp_data: *const NOTIFYICONDATAW) -> BOOL;
}

/// Detects the local Windows timezone UTC offset in seconds via `GetTimeZoneInformation`.
/// Win32 defines `Bias` as `UTC = local + bias` (in minutes), so the offset is `-effective_bias * 60`.
pub fn detect_windows_tz_offset_secs() -> Option<i32> {
    let mut tzi = TIME_ZONE_INFORMATION {
        bias: 0,
        standard_name: [0u16; 32],
        standard_date: SYSTEMTIME::default(),
        standard_bias: 0,
        daylight_name: [0u16; 32],
        daylight_date: SYSTEMTIME::default(),
        daylight_bias: 0,
    };
    let tz_id = unsafe { GetTimeZoneInformation(&mut tzi) };
    if tz_id == TIME_ZONE_ID_INVALID {
        return None;
    }
    let effective_bias_mins = match tz_id {
        TIME_ZONE_ID_STANDARD => tzi.bias.saturating_add(tzi.standard_bias),
        TIME_ZONE_ID_DAYLIGHT => tzi.bias.saturating_add(tzi.daylight_bias),
        _ => tzi.bias,
    };
    Some(effective_bias_mins.saturating_mul(-60))
}

/// Attaches to an interactive parent console (`cmd.exe` / `powershell.exe`) ONLY when printing
/// `--help` or CLI argument errors, without ever opening a new console window.
pub fn attach_parent_console_for_cli_output() {
    unsafe {
        let current_err = GetStdHandle(STD_ERROR_HANDLE);
        if current_err.is_null() || (current_err as isize) == INVALID_HANDLE_VALUE_ISIZE {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

/// Signals an already-running `halfcutd.exe` tray instance to open/focus `halfcut_settings.exe`.
pub fn notify_existing_tray_open_settings() -> bool {
    unsafe {
        let existing = FindWindowW(tray_class_name().as_ptr(), ptr::null());
        if !existing.is_null() {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            return PostMessageW(existing, WM_TRAY_OPEN_SETTINGS, 0, 0) != 0;
        }
    }
    false
}

fn to_wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn winui_activator_class_name() -> &'static [u16] {
    static NAME: OnceLock<Vec<u16>> = OnceLock::new();
    NAME.get_or_init(|| to_wide_z("HalfcutWinUI3SettingsActivator"))
}

fn discover_winui_binary(exe_name: &str) -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let candidate = dir.join(exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        let candidate = PathBuf::from(pf).join("halfcut").join("bin").join(exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn discover_winui_settings_exe() -> Option<PathBuf> {
    discover_winui_binary("halfcut_settings.exe")
}

fn ui_host_mutex_name() -> &'static [u16] {
    static NAME: OnceLock<Vec<u16>> = OnceLock::new();
    NAME.get_or_init(|| to_wide_z("Local\\HalfcutWinUI3UiHostMutex"))
}

fn is_winui_ui_host_running() -> bool {
    let h = unsafe { OpenMutexW(SYNCHRONIZE_ACCESS, 0, ui_host_mutex_name().as_ptr()) };
    if !h.is_null() {
        unsafe {
            let _ = CloseHandle(h);
        }
        true
    } else {
        false
    }
}

fn ensure_winui_ui_host_running() {
    if is_winui_ui_host_running() {
        return;
    }
    if let Some(exe_path) = discover_winui_binary("halfcut_ui_host.exe") {
        let mut cmd = Command::new(&exe_path);
        if let Some(parent) = exe_path.parent() {
            cmd.current_dir(parent);
        }
        let _ = cmd.spawn();
    }
}

fn shutdown_winui_ui_host() {
    if !is_winui_ui_host_running() {
        return;
    }
    let endpoint = default_ui_host_endpoint();
    let Ok(mut stream) = WinNamedPipeStream::connect_with_timeout(
        &endpoint,
        Duration::from_millis(45),
        Some(Duration::from_millis(120)),
    ) else {
        return;
    };

    // Authenticate first with CMD_AUTH (0x07) + 32-byte token when available.
    if let Ok(token) = load_auth_token() {
        let mut auth_pkt = [0u8; 8 + 1 + 32];
        auth_pkt[0..4].copy_from_slice(b"HCU1");
        auth_pkt[4..8].copy_from_slice(&33u32.to_le_bytes());
        auth_pkt[8] = 0x07;
        auth_pkt[9..41].copy_from_slice(&token);
        let _ = stream.write_all(&auth_pkt);
    }

    // HCU1 frame with 1-byte payload CMD_SHUTDOWN_HOST (0x05)
    let pkt: [u8; 9] = [b'H', b'C', b'U', b'1', 1, 0, 0, 0, 0x05];
    let _ = stream.write_all(&pkt);
}

fn launch_or_focus_winui_settings(endpoint: &str) {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let activator = FindWindowW(winui_activator_class_name().as_ptr(), ptr::null());
        if !activator.is_null() && PostMessageW(activator, WM_WINUI_ACTIVATE, 0, 0) != 0 {
            return;
        }
    }
    if let Some(exe_path) = discover_winui_settings_exe() {
        let mut cmd = Command::new(&exe_path);
        if let Some(parent) = exe_path.parent() {
            cmd.current_dir(parent);
        }
        cmd.arg("--endpoint").arg(endpoint);
        let _ = cmd.spawn();
    }
}

fn create_halfcut_tray_hicon() -> (HICON, bool) {
    let raw_metric = unsafe { GetSystemMetrics(SM_CXSMICON) };
    let size = if raw_metric > 0 {
        (raw_metric as usize).clamp(16, 64)
    } else {
        32
    };

    let (bgra, and_mask) = render_halfcut_icon_bgra(size);
    let bmi = BITMAPINFO {
        bmi_header: BITMAPINFOHEADER {
            bi_size: std::mem::size_of::<BITMAPINFOHEADER>() as DWORD,
            bi_width: size as i32,
            bi_height: -(size as i32), // top-down DIB
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: BI_RGB,
            bi_size_image: bgra.len() as DWORD,
            bi_x_pels_per_meter: 0,
            bi_y_pels_per_meter: 0,
            bi_clr_used: 0,
            bi_clr_important: 0,
        },
        bmi_colors: [0],
    };

    let mut bits_ptr: *mut c_void = ptr::null_mut();
    let hbm_color = unsafe {
        CreateDIBSection(
            ptr::null_mut(),
            &bmi,
            DIB_RGB_COLORS,
            &mut bits_ptr,
            ptr::null_mut(),
            0,
        )
    };
    if hbm_color.is_null() || bits_ptr.is_null() {
        if !hbm_color.is_null() {
            unsafe {
                let _ = DeleteObject(hbm_color);
            }
        }
        let fallback = unsafe { LoadIconW(ptr::null_mut(), IDI_APPLICATION_MAKEINTRESOURCE) };
        return (fallback, false);
    }

    unsafe {
        ptr::copy_nonoverlapping(bgra.as_ptr(), bits_ptr as *mut u8, bgra.len());
    }

    let hbm_mask = unsafe {
        CreateBitmap(
            size as i32,
            size as i32,
            1,
            1,
            and_mask.as_ptr() as *const c_void,
        )
    };
    if hbm_mask.is_null() {
        unsafe {
            let _ = DeleteObject(hbm_color);
        }
        let fallback = unsafe { LoadIconW(ptr::null_mut(), IDI_APPLICATION_MAKEINTRESOURCE) };
        return (fallback, false);
    }

    let icon_info = ICONINFO {
        f_icon: 1,
        x_hotspot: 0,
        y_hotspot: 0,
        hbm_mask,
        hbm_color,
    };
    let hicon = unsafe { CreateIconIndirect(&icon_info) };
    unsafe {
        let _ = DeleteObject(hbm_mask);
        let _ = DeleteObject(hbm_color);
    }

    if !hicon.is_null() {
        (hicon, true)
    } else {
        let fallback = unsafe { LoadIconW(ptr::null_mut(), IDI_APPLICATION_MAKEINTRESOURCE) };
        (fallback, false)
    }
}

struct TrayWindowState {
    daemon: RunningDaemon,
    hwnd: HWND,
    hicon: HICON,
    owns_hicon: bool,
    icon_added: bool,
    taskbar_created_msg: UINT,
    last_tooltip: String,
    poll_tick: u32,
}

impl TrayWindowState {
    fn base_nid(&self, tip: &str) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cb_size: std::mem::size_of::<NOTIFYICONDATAW>() as DWORD,
            h_wnd: self.hwnd,
            u_id: TRAY_ICON_UID,
            u_flags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            u_callback_message: WM_TRAY_CALLBACK,
            h_icon: self.hicon,
            sz_tip: encode_utf16_fixed(tip),
            dw_state: 0,
            dw_state_mask: 0,
            sz_info: [0u16; 256],
            u_timeout_or_version: 0,
            sz_info_title: [0u16; 64],
            dw_info_flags: 0,
            guid_item: GUID::default(),
            h_balloon_icon: ptr::null_mut(),
        }
    }

    fn current_tooltip(&self) -> String {
        match self.daemon.core.lock() {
            Ok(guard) => guard
                .tray_summary(&self.daemon.bound_endpoint)
                .tooltip_text(),
            Err(poisoned) => poisoned
                .into_inner()
                .tray_summary(&self.daemon.bound_endpoint)
                .tooltip_text(),
        }
    }

    fn add_or_restore_tray_icon(&mut self) {
        if self.hwnd.is_null() {
            return;
        }
        let tip = self.current_tooltip();
        let nid = self.base_nid(&tip);
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
        if ok != 0 {
            self.icon_added = true;
            self.last_tooltip = tip;
        } else {
            let mod_ok = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
            if mod_ok != 0 {
                self.icon_added = true;
                self.last_tooltip = tip;
            }
        }
    }

    fn sync_tooltip_if_changed(&mut self) {
        if !self.icon_added || self.hwnd.is_null() {
            return;
        }
        let tip = self.current_tooltip();
        if tip != self.last_tooltip {
            let nid = self.base_nid(&tip);
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            }
            self.last_tooltip = tip;
        }
    }

    fn open_settings_app(&mut self) {
        self.sync_tooltip_if_changed();
        launch_or_focus_winui_settings(&self.daemon.bound_endpoint);
    }

    fn toggle_incognito_mode(&mut self) {
        let next = match self.daemon.core.lock() {
            Ok(mut guard) => {
                let target = !guard.is_incognito_mode();
                if let Err(err) = guard.set_incognito_mode(target) {
                    eprintln!("halfcutd: warning: failed to save incognito mode: {err}");
                }
                target
            }
            Err(poisoned) => {
                let mut guard = poisoned.into_inner();
                let target = !guard.is_incognito_mode();
                if let Err(err) = guard.set_incognito_mode(target) {
                    eprintln!("halfcutd: warning: failed to save incognito mode: {err}");
                }
                target
            }
        };
        let _ = next;
        self.sync_tooltip_if_changed();
    }

    fn show_context_menu(&mut self) {
        if self.hwnd.is_null() {
            return;
        }
        let summary = match self.daemon.core.lock() {
            Ok(guard) => guard.tray_summary(&self.daemon.bound_endpoint),
            Err(poisoned) => poisoned
                .into_inner()
                .tray_summary(&self.daemon.bound_endpoint),
        };

        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            return;
        }

        let header_w = to_wide_z(&summary.menu_model_line());
        let open_w = to_wide_z("設定を開く...");
        let incognito_w = to_wide_z("シークレットモード（学習一時停止）");
        let exit_w = to_wide_z("終了");
        let incognito_flags = if summary.incognito_mode {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };

        unsafe {
            let _ = AppendMenuW(
                menu,
                MF_STRING | MF_GRAYED | MF_DISABLED,
                IDM_STATUS_HEADER,
                header_w.as_ptr(),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
            let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN_SETTINGS, open_w.as_ptr());
            let _ = AppendMenuW(menu, incognito_flags, IDM_TOGGLE_INCOGNITO, incognito_w.as_ptr());
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
            let _ = AppendMenuW(menu, MF_STRING, IDM_EXIT, exit_w.as_ptr());

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                ptr::null(),
            );
            let _ = DestroyMenu(menu);
        }
    }

    fn remove_tray_icon(&mut self) {
        if self.icon_added && !self.hwnd.is_null() {
            let nid = NOTIFYICONDATAW {
                cb_size: std::mem::size_of::<NOTIFYICONDATAW>() as DWORD,
                h_wnd: self.hwnd,
                u_id: TRAY_ICON_UID,
                u_flags: 0,
                u_callback_message: 0,
                h_icon: ptr::null_mut(),
                sz_tip: [0u16; 128],
                dw_state: 0,
                dw_state_mask: 0,
                sz_info: [0u16; 256],
                u_timeout_or_version: 0,
                sz_info_title: [0u16; 64],
                dw_info_flags: 0,
                guid_item: GUID::default(),
                h_balloon_icon: ptr::null_mut(),
            };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.icon_added = false;
        }
    }
}

impl Drop for TrayWindowState {
    fn drop(&mut self) {
        self.remove_tray_icon();
        if self.owns_hicon && !self.hicon.is_null() {
            unsafe {
                let _ = DestroyIcon(self.hicon);
            }
            self.hicon = ptr::null_mut();
        }
    }
}

static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
static ACTIVE_TRAY_HWND: AtomicIsize = AtomicIsize::new(0);

fn tray_class_name() -> &'static [u16] {
    static NAME: OnceLock<Vec<u16>> = OnceLock::new();
    NAME.get_or_init(|| to_wide_z("HalfcutDaemonTrayHiddenWindow"))
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: UINT,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayWindowState };

    if !state_ptr.is_null() {
        let state = unsafe { &mut *state_ptr };
        if state.taskbar_created_msg != 0 && msg == state.taskbar_created_msg {
            state.add_or_restore_tray_icon();
            return 0;
        }

        match msg {
            WM_TRAY_CALLBACK => {
                let event = (l_param as u32) & 0xFFFF;
                if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
                    state.show_context_menu();
                } else if event == WM_LBUTTONUP || event == NIN_SELECT || event == NIN_KEYSELECT {
                    state.open_settings_app();
                }
                return 0;
            }
            WM_COMMAND => {
                let cmd_id = w_param & 0xFFFF;
                match cmd_id {
                    IDM_OPEN_SETTINGS => state.open_settings_app(),
                    IDM_TOGGLE_INCOGNITO => state.toggle_incognito_mode(),
                    IDM_EXIT => {
                        state.daemon.request_shutdown_and_save();
                        state.remove_tray_icon();
                        unsafe {
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                    _ => {}
                }
                return 0;
            }
            WM_TRAY_OPEN_SETTINGS => {
                state.open_settings_app();
                return 0;
            }
            WM_TRAY_WAKE_SHUTDOWN => {
                state.remove_tray_icon();
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return 0;
            }
            WM_TIMER => {
                if w_param == TIMER_ID_SHUTDOWN_POLL {
                    if state.daemon.shutdown.load(Ordering::Acquire) {
                        state.remove_tray_icon();
                        unsafe {
                            let _ = DestroyWindow(hwnd);
                        }
                    } else {
                        state.poll_tick = state.poll_tick.wrapping_add(1);
                        if state.poll_tick.is_multiple_of(5) {
                            state.sync_tooltip_if_changed();
                        }
                        if state.poll_tick.is_multiple_of(15) {
                            ensure_winui_ui_host_running();
                        }
                    }
                }
                return 0;
            }
            WM_QUERYENDSESSION => {
                return 1;
            }
            WM_ENDSESSION => {
                if w_param != 0 {
                    state.daemon.request_shutdown_and_save();
                    state.remove_tray_icon();
                }
                return 0;
            }
            WM_CLOSE => {
                state.daemon.request_shutdown_and_save();
                state.remove_tray_icon();
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return 0;
            }
            WM_DESTROY => {
                unsafe {
                    let _ = KillTimer(hwnd, TIMER_ID_SHUTDOWN_POLL);
                }
                state.remove_tray_icon();
                ACTIVE_TRAY_HWND.store(0, Ordering::Release);
                unsafe {
                    PostQuitMessage(0);
                }
                return 0;
            }
            _ => {}
        }
    } else if msg == WM_DESTROY {
        unsafe {
            PostQuitMessage(0);
        }
        return 0;
    }

    unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) }
}

/// Runs `halfcutd` silently in the Windows System Tray until exited from `halfcut_settings.exe`,
/// stopped via `halfcut daemon-stop` IPC, or logged off by Windows.
pub fn run_with_system_tray(
    mut daemon: RunningDaemon,
    open_settings_on_start: bool,
) -> Result<(), String> {
    daemon.set_on_shutdown_hook(Box::new(|| {
        let raw_hwnd = ACTIVE_TRAY_HWND.load(Ordering::Acquire);
        if raw_hwnd != 0 {
            unsafe {
                let _ = PostMessageW(raw_hwnd as HWND, WM_TRAY_WAKE_SHUTDOWN, 0, 0);
            }
        }
    }));

    let hinst = unsafe { GetModuleHandleW(ptr::null()) };
    if !CLASS_REGISTERED.load(Ordering::Acquire) {
        let wc = WNDCLASSEXW {
            cb_size: std::mem::size_of::<WNDCLASSEXW>() as UINT,
            style: 0,
            lpfn_wnd_proc: tray_wnd_proc,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: ptr::null_mut(),
            h_cursor: ptr::null_mut(),
            hbr_background: ptr::null_mut(),
            lpsz_menu_name: ptr::null(),
            lpsz_class_name: tray_class_name().as_ptr(),
            h_icon_sm: ptr::null_mut(),
        };
        unsafe {
            let _ = RegisterClassExW(&wc);
        }
        CLASS_REGISTERED.store(true, Ordering::Release);
    }

    let window_title = to_wide_z("Halfcut Japanese IME Daemon");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            tray_class_name().as_ptr(),
            window_title.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            hinst,
            ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        daemon.join();
        return Err("CreateWindowExW failed for Halfcut system tray window".to_string());
    }

    let taskbar_created_name = to_wide_z("TaskbarCreated");
    let taskbar_created_msg = unsafe { RegisterWindowMessageW(taskbar_created_name.as_ptr()) };

    unsafe {
        for allowed_msg in [
            WM_TRAY_CALLBACK,
            WM_TRAY_WAKE_SHUTDOWN,
            WM_TRAY_OPEN_SETTINGS,
        ] {
            let _ = ChangeWindowMessageFilterEx(hwnd, allowed_msg, MSGFLT_ALLOW, ptr::null_mut());
        }
        if taskbar_created_msg != 0 {
            let _ = ChangeWindowMessageFilterEx(
                hwnd,
                taskbar_created_msg,
                MSGFLT_ALLOW,
                ptr::null_mut(),
            );
        }
    }

    let (hicon, owns_hicon) = create_halfcut_tray_hicon();
    let mut state = Box::new(TrayWindowState {
        daemon,
        hwnd,
        hicon,
        owns_hicon,
        icon_added: false,
        taskbar_created_msg,
        last_tooltip: String::new(),
        poll_tick: 0,
    });

    let state_ptr = (&mut *state as *mut TrayWindowState) as isize;
    ACTIVE_TRAY_HWND.store(hwnd as isize, Ordering::Release);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr);
        let _ = SetTimer(
            hwnd,
            TIMER_ID_SHUTDOWN_POLL,
            SHUTDOWN_POLL_INTERVAL_MS,
            ptr::null(),
        );
    }

    state.add_or_restore_tray_icon();
    ensure_winui_ui_host_running();
    if open_settings_on_start {
        state.open_settings_app();
    }

    if state.daemon.shutdown.load(Ordering::Acquire) {
        state.remove_tray_icon();
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    let mut msg = MSG {
        hwnd: ptr::null_mut(),
        message: 0,
        w_param: 0,
        l_param: 0,
        time: 0,
        pt: POINT::default(),
    };
    loop {
        let ret = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
        if ret <= 0 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }

    ACTIVE_TRAY_HWND.store(0, Ordering::Release);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    state.remove_tray_icon();
    shutdown_winui_ui_host();
    state.daemon.shutdown.store(true, Ordering::Release);
    state.daemon.join_in_place();
    drop(state);
    Ok(())
}
