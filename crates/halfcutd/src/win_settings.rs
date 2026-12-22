#![allow(clippy::upper_case_acronyms)]

//! Native Windows 11 Fluent Design (`WinUI 3 Settings`) window for `halfcutd.exe`.
//!
//! Zero external crate dependencies (`std`-only): uses Win32 GDI offscreen double-buffering,
//! `dwmapi.dll` immersive dark/light caption unified chrome & hardware rounded corners,
//! OS `AppsUseLightTheme` auto-tracking (`WM_SETTINGCHANGE`), Per-Monitor High-DPI v2 scaling
//! (`WM_DPICHANGED`), and `Segoe Fluent Icons` + `Yu Gothic UI` ClearType typography.

use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::process::Command;
use std::ptr;
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use halfcut_ipc::{ForcedInputMode, IpcRequest};
use halfcutd::RunningDaemon;
use halfcutd::settings_ui::{
    BASE_DPI, ButtonRole, CardBody, FluentPalette, MetricKind, RectI32, SETTINGS_DEFAULT_HEIGHT_PX,
    SETTINGS_DEFAULT_WIDTH_PX, SETTINGS_MIN_HEIGHT_PX, SETTINGS_MIN_WIDTH_PX, SettingsAction,
    SettingsLayout, SettingsPage, ToggleId, scale_px, unpack_rgb,
};
use halfcutd::tray_assets::{TrayStatusSummary, render_halfcut_icon_bgra};

type BOOL = i32;
type UINT = u32;
type DWORD = u32;
type ATOM = u16;
type WPARAM = usize;
type LPARAM = isize;
type LRESULT = isize;
type HRESULT = i32;
type HMODULE = *mut c_void;
type HINSTANCE = *mut c_void;
type HWND = *mut c_void;
type HDC = *mut c_void;
type HICON = *mut c_void;
type HCURSOR = *mut c_void;
type HBRUSH = *mut c_void;
type HPEN = *mut c_void;
type HFONT = *mut c_void;
type HBITMAP = *mut c_void;
type HGDIOBJ = *mut c_void;
type HMENU = *mut c_void;
type HMONITOR = *mut c_void;
type HKEY = *mut c_void;
type COLORREF = u32;

const WS_OVERLAPPEDWINDOW: DWORD = 0x00CF_0000;
const WS_CLIPCHILDREN: DWORD = 0x0200_0000;

const SW_SHOWNORMAL: i32 = 1;
const SW_SHOW: i32 = 5;
const SW_RESTORE: i32 = 9;

const SWP_NOZORDER: UINT = 0x0004;
const SWP_NOACTIVATE: UINT = 0x0010;

const WM_DESTROY: UINT = 0x0002;
const WM_SIZE: UINT = 0x0005;
const WM_PAINT: UINT = 0x000F;
const WM_CLOSE: UINT = 0x0010;
const WM_ERASEBKGND: UINT = 0x0014;
const WM_SETTINGCHANGE: UINT = 0x001A;
const WM_SETCURSOR: UINT = 0x0020;
const WM_GETMINMAXINFO: UINT = 0x0024;
const WM_SETICON: UINT = 0x0080;
const WM_KEYDOWN: UINT = 0x0100;
const WM_TIMER: UINT = 0x0113;
const WM_MOUSEMOVE: UINT = 0x0200;
const WM_LBUTTONDOWN: UINT = 0x0201;
const WM_LBUTTONUP: UINT = 0x0202;
const WM_MOUSEWHEEL: UINT = 0x020A;
const WM_MOUSELEAVE: UINT = 0x02A3;
const WM_DPICHANGED: UINT = 0x02E0;

const ICON_SMALL: WPARAM = 0;
const ICON_BIG: WPARAM = 1;
const HTCLIENT: i16 = 1;
const WHEEL_DELTA: i32 = 120;
const TME_LEAVE: DWORD = 0x0000_0002;

const VK_ESCAPE: usize = 0x1B;
const VK_PRIOR: usize = 0x21; // PageUp
const VK_NEXT: usize = 0x22; // PageDown
const VK_UP: usize = 0x26;
const VK_DOWN: usize = 0x28;
const VK_F5: usize = 0x74;
const VK_CONTROL: i32 = 0x11;

const GWLP_USERDATA: i32 = -21;

const IDC_ARROW_RES: *const u16 = 32512usize as *const u16;
const IDC_HAND_RES: *const u16 = 32649usize as *const u16;

const MONITOR_DEFAULTTONEAREST: DWORD = 0x0000_0002;
const MDT_EFFECTIVE_DPI: i32 = 0;
const SPI_GETWORKAREA: UINT = 0x0030;
const LOGPIXELSX: i32 = 88;

const TRANSPARENT: i32 = 1;
const PS_SOLID: i32 = 0;
const SRCCOPY: DWORD = 0x00CC_0020;
const BI_RGB: DWORD = 0;
const DIB_RGB_COLORS: UINT = 0;
const GGI_MARK_NONEXISTING_GLYPHS: DWORD = 0x0001;

const DEFAULT_CHARSET: DWORD = 1;
const OUT_DEFAULT_PRECIS: DWORD = 0;
const CLIP_DEFAULT_PRECIS: DWORD = 0;
const CLEARTYPE_QUALITY: DWORD = 5;
const DEFAULT_PITCH: DWORD = 0;

const FW_NORMAL: i32 = 400;
const FW_MEDIUM: i32 = 500;
const FW_SEMIBOLD: i32 = 600;
const FW_BOLD: i32 = 700;

const DT_LEFT: UINT = 0x0000_0000;
const DT_CENTER: UINT = 0x0000_0001;
const DT_RIGHT: UINT = 0x0000_0002;
const DT_VCENTER: UINT = 0x0000_0004;
const DT_SINGLELINE: UINT = 0x0000_0020;
const DT_NOPREFIX: UINT = 0x0000_0800;
const DT_END_ELLIPSIS: UINT = 0x0000_8000;
const DT_PATH_ELLIPSIS: UINT = 0x0000_4000;
const DT_CALCRECT: UINT = 0x0000_0400;

const DWMWA_USE_IMMERSIVE_DARK_MODE: DWORD = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: DWORD = 33;
const DWMWA_BORDER_COLOR: DWORD = 34;
const DWMWA_CAPTION_COLOR: DWORD = 35;
const DWMWA_TEXT_COLOR: DWORD = 36;
const DWMWCP_ROUND: DWORD = 2;

const HKEY_CURRENT_USER_VAL: HKEY = (0x8000_0001u32 as i32 as isize) as HKEY;
const RRF_RT_REG_DWORD: DWORD = 0x0000_0010;

const TIMER_ID_LIVE_REFRESH: usize = 101;
const TIMER_ID_BANNER_DISMISS: usize = 102;
const LIVE_REFRESH_INTERVAL_MS: UINT = 1000;
const BANNER_DISMISS_MS: UINT = 4200;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct POINT {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RECT {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl From<RectI32> for RECT {
    fn from(r: RectI32) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}

#[repr(C)]
struct MINMAXINFO {
    pt_reserved: POINT,
    pt_max_size: POINT,
    pt_max_position: POINT,
    pt_min_track_size: POINT,
    pt_max_track_size: POINT,
}

#[repr(C)]
struct MONITORINFO {
    cb_size: DWORD,
    rc_monitor: RECT,
    rc_work: RECT,
    dw_flags: DWORD,
}

#[repr(C)]
struct PAINTSTRUCT {
    hdc: HDC,
    f_erase: BOOL,
    rc_paint: RECT,
    f_restore: BOOL,
    f_inc_update: BOOL,
    rgb_reserved: [u8; 32],
}

#[repr(C)]
struct TRACKMOUSEEVENT {
    cb_size: DWORD,
    dw_flags: DWORD,
    hwnd_track: HWND,
    dw_hover_time: DWORD,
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

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<MINMAXINFO>() == 40);
    assert!(std::mem::size_of::<PAINTSTRUCT>() == 72);
    assert!(std::mem::size_of::<TRACKMOUSEEVENT>() == 24);
};

type DwmSetWindowAttributeFn =
    unsafe extern "system" fn(HWND, DWORD, *const c_void, DWORD) -> HRESULT;
type GetDpiForWindowFn = unsafe extern "system" fn(HWND) -> UINT;
type GetDpiForMonitorFn = unsafe extern "system" fn(HMONITOR, i32, *mut UINT, *mut UINT) -> HRESULT;
type SetProcessDpiAwarenessContextFn = unsafe extern "system" fn(isize) -> BOOL;
type SetProcessDpiAwarenessFn = unsafe extern "system" fn(i32) -> HRESULT;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(lp_module_name: *const u16) -> HMODULE;
    fn LoadLibraryW(lp_lib_file_name: *const u16) -> HMODULE;
    fn GetProcAddress(h_module: HMODULE, lp_proc_name: *const u8) -> *const c_void;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(
        hkey: HKEY,
        lp_sub_key: *const u16,
        lp_value: *const u16,
        dw_flags: DWORD,
        pdw_type: *mut DWORD,
        pv_data: *mut c_void,
        pcb_data: *mut DWORD,
    ) -> i32;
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
    fn DestroyWindow(h_wnd: HWND) -> BOOL;
    fn IsWindow(h_wnd: HWND) -> BOOL;
    fn IsIconic(h_wnd: HWND) -> BOOL;
    fn ShowWindow(h_wnd: HWND, n_cmd_show: i32) -> BOOL;
    fn BringWindowToTop(h_wnd: HWND) -> BOOL;
    fn SetForegroundWindow(h_wnd: HWND) -> BOOL;
    fn SetWindowPos(
        h_wnd: HWND,
        h_wnd_insert_after: HWND,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        u_flags: UINT,
    ) -> BOOL;
    fn AdjustWindowRectEx(
        lp_rect: *mut RECT,
        dw_style: DWORD,
        b_menu: BOOL,
        dw_ex_style: DWORD,
    ) -> BOOL;
    fn GetClientRect(h_wnd: HWND, lp_rect: *mut RECT) -> BOOL;
    fn InvalidateRect(h_wnd: HWND, lp_rect: *const RECT, b_erase: BOOL) -> BOOL;
    fn BeginPaint(h_wnd: HWND, lp_paint: *mut PAINTSTRUCT) -> HDC;
    fn EndPaint(h_wnd: HWND, lp_paint: *const PAINTSTRUCT) -> BOOL;
    fn FillRect(h_dc: HDC, lprc: *const RECT, hbr: HBRUSH) -> i32;
    fn DrawTextW(
        hdc: HDC,
        lpch_text: *const u16,
        cch_text: i32,
        lprc: *mut RECT,
        format: UINT,
    ) -> i32;
    fn LoadCursorW(h_instance: HINSTANCE, lp_cursor_name: *const u16) -> HCURSOR;
    fn SetCursor(h_cursor: HCURSOR) -> HCURSOR;
    fn SetCapture(h_wnd: HWND) -> HWND;
    fn ReleaseCapture() -> BOOL;
    fn TrackMouseEvent(lp_event_track: *mut TRACKMOUSEEVENT) -> BOOL;
    fn GetCursorPos(lp_point: *mut POINT) -> BOOL;
    fn MonitorFromPoint(pt: POINT, dw_flags: DWORD) -> HMONITOR;
    fn GetMonitorInfoW(h_monitor: HMONITOR, lpmi: *mut MONITORINFO) -> BOOL;
    fn SystemParametersInfoW(
        ui_action: UINT,
        ui_param: UINT,
        pv_param: *mut c_void,
        f_win_ini: UINT,
    ) -> BOOL;
    fn GetDC(h_wnd: HWND) -> HDC;
    fn ReleaseDC(h_wnd: HWND, h_dc: HDC) -> i32;
    fn SetWindowLongPtrW(h_wnd: HWND, n_index: i32, dw_new_long: isize) -> isize;
    fn GetWindowLongPtrW(h_wnd: HWND, n_index: i32) -> isize;
    fn SendMessageW(h_wnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> LRESULT;
    fn DefWindowProcW(h_wnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> LRESULT;
    fn SetTimer(
        h_wnd: HWND,
        n_id_event: usize,
        u_elapse: UINT,
        lp_timer_func: *const c_void,
    ) -> usize;
    fn KillTimer(h_wnd: HWND, u_id_event: usize) -> BOOL;
    fn GetKeyState(n_virt_key: i32) -> i16;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(hdc: HDC) -> HDC;
    fn DeleteDC(hdc: HDC) -> BOOL;
    fn CreateCompatibleBitmap(hdc: HDC, cx: i32, cy: i32) -> HBITMAP;
    fn BitBlt(
        hdc: HDC,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        hdc_src: HDC,
        x1: i32,
        y1: i32,
        rop: DWORD,
    ) -> BOOL;
    fn StretchDIBits(
        hdc: HDC,
        x_dest: i32,
        y_dest: i32,
        dest_width: i32,
        dest_height: i32,
        x_src: i32,
        y_src: i32,
        src_width: i32,
        src_height: i32,
        lp_bits: *const c_void,
        lpbmi: *const BITMAPINFO,
        i_usage: UINT,
        rop: DWORD,
    ) -> i32;
    fn CreateSolidBrush(color: COLORREF) -> HBRUSH;
    fn CreatePen(i_style: i32, c_width: i32, color: COLORREF) -> HPEN;
    fn RoundRect(
        hdc: HDC,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        width: i32,
        height: i32,
    ) -> BOOL;
    fn Ellipse(hdc: HDC, left: i32, top: i32, right: i32, bottom: i32) -> BOOL;
    fn SelectObject(hdc: HDC, h: HGDIOBJ) -> HGDIOBJ;
    fn DeleteObject(ho: HGDIOBJ) -> BOOL;
    fn SetBkMode(hdc: HDC, mode: i32) -> i32;
    fn SetTextColor(hdc: HDC, color: COLORREF) -> COLORREF;
    fn CreateFontW(
        c_height: i32,
        c_width: i32,
        c_escapement: i32,
        c_orientation: i32,
        c_weight: i32,
        b_italic: DWORD,
        b_underline: DWORD,
        b_strike_out: DWORD,
        i_char_set: DWORD,
        i_out_precision: DWORD,
        i_clip_precision: DWORD,
        i_quality: DWORD,
        i_pitch_and_family: DWORD,
        psz_face_name: *const u16,
    ) -> HFONT;
    fn GetDeviceCaps(hdc: HDC, index: i32) -> i32;
    fn GetGlyphIndicesW(hdc: HDC, lpstr: *const u16, c: i32, pgi: *mut u16, fl: DWORD) -> DWORD;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(
        hwnd: HWND,
        lp_operation: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show_cmd: i32,
    ) -> isize;
}

fn to_wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Enables Per-Monitor v2 High-DPI awareness for `halfcutd.exe` before any windows are created.
pub fn enable_per_monitor_dpi_awareness() {
    unsafe {
        let u32_name = to_wide_z("user32.dll");
        let mut h_user = GetModuleHandleW(u32_name.as_ptr());
        if h_user.is_null() {
            h_user = LoadLibraryW(u32_name.as_ptr());
        }
        if !h_user.is_null() {
            let raw = GetProcAddress(h_user, c"SetProcessDpiAwarenessContext".as_ptr().cast());
            if !raw.is_null() {
                let set_ctx: SetProcessDpiAwarenessContextFn = std::mem::transmute(raw);
                // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = (DPI_AWARENESS_CONTEXT)-4
                if set_ctx(-4isize) != 0 {
                    return;
                }
            }
        }
        let shcore_name = to_wide_z("shcore.dll");
        let h_sh = LoadLibraryW(shcore_name.as_ptr());
        if !h_sh.is_null() {
            let raw = GetProcAddress(h_sh, c"SetProcessDpiAwareness".as_ptr().cast());
            if !raw.is_null() {
                let set_aw: SetProcessDpiAwarenessFn = std::mem::transmute(raw);
                // PROCESS_PER_MONITOR_DPI_AWARE = 2
                let _ = set_aw(2);
            }
        }
    }
}

fn resolve_dwm_set_window_attribute() -> Option<DwmSetWindowAttributeFn> {
    static CACHE: OnceLock<Option<DwmSetWindowAttributeFn>> = OnceLock::new();
    *CACHE.get_or_init(|| unsafe {
        let dll = to_wide_z("dwmapi.dll");
        let hmod = LoadLibraryW(dll.as_ptr());
        if hmod.is_null() {
            return None;
        }
        let raw = GetProcAddress(hmod, c"DwmSetWindowAttribute".as_ptr().cast());
        if raw.is_null() {
            None
        } else {
            Some(std::mem::transmute::<*const c_void, DwmSetWindowAttributeFn>(raw))
        }
    })
}

fn resolve_get_dpi_for_window() -> Option<GetDpiForWindowFn> {
    static CACHE: OnceLock<Option<GetDpiForWindowFn>> = OnceLock::new();
    *CACHE.get_or_init(|| unsafe {
        let dll = to_wide_z("user32.dll");
        let mut hmod = GetModuleHandleW(dll.as_ptr());
        if hmod.is_null() {
            hmod = LoadLibraryW(dll.as_ptr());
        }
        if hmod.is_null() {
            return None;
        }
        let raw = GetProcAddress(hmod, c"GetDpiForWindow".as_ptr().cast());
        if raw.is_null() {
            None
        } else {
            Some(std::mem::transmute::<*const c_void, GetDpiForWindowFn>(raw))
        }
    })
}

fn resolve_get_dpi_for_monitor() -> Option<GetDpiForMonitorFn> {
    static CACHE: OnceLock<Option<GetDpiForMonitorFn>> = OnceLock::new();
    *CACHE.get_or_init(|| unsafe {
        let dll = to_wide_z("shcore.dll");
        let hmod = LoadLibraryW(dll.as_ptr());
        if hmod.is_null() {
            return None;
        }
        let raw = GetProcAddress(hmod, c"GetDpiForMonitor".as_ptr().cast());
        if raw.is_null() {
            None
        } else {
            Some(std::mem::transmute::<*const c_void, GetDpiForMonitorFn>(
                raw,
            ))
        }
    })
}

/// Queries Windows `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme`
/// to follow the user's live Windows 11 Light or Dark app mode automatically.
fn query_system_prefers_dark_mode() -> bool {
    let subkey = to_wide_z("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let value = to_wide_z("AppsUseLightTheme");
    let mut data: DWORD = 1;
    let mut size: DWORD = std::mem::size_of::<DWORD>() as DWORD;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER_VAL,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            ptr::null_mut(),
            (&mut data as *mut DWORD) as *mut c_void,
            &mut size,
        )
    };
    if status == 0 { data == 0 } else { true }
}

fn active_palette() -> FluentPalette {
    if query_system_prefers_dark_mode() {
        FluentPalette::dark()
    } else {
        FluentPalette::light()
    }
}

fn apply_win11_fluent_window_chrome(hwnd: HWND, palette: &FluentPalette) {
    if hwnd.is_null() {
        return;
    }
    let Some(dwm_set) = resolve_dwm_set_window_attribute() else {
        return;
    };
    unsafe {
        let dark: BOOL = if palette.is_dark { 1 } else { 0 };
        let _ = dwm_set(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const BOOL) as *const c_void,
            std::mem::size_of::<BOOL>() as DWORD,
        );
        let corner: DWORD = DWMWCP_ROUND;
        let _ = dwm_set(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWORD) as *const c_void,
            std::mem::size_of::<DWORD>() as DWORD,
        );
        let caption: COLORREF = palette.window_bg;
        let _ = dwm_set(
            hwnd,
            DWMWA_CAPTION_COLOR,
            (&caption as *const COLORREF) as *const c_void,
            std::mem::size_of::<COLORREF>() as DWORD,
        );
        let text: COLORREF = palette.text_primary;
        let _ = dwm_set(
            hwnd,
            DWMWA_TEXT_COLOR,
            (&text as *const COLORREF) as *const c_void,
            std::mem::size_of::<COLORREF>() as DWORD,
        );
        let border: COLORREF = palette.card_border;
        let _ = dwm_set(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&border as *const COLORREF) as *const c_void,
            std::mem::size_of::<COLORREF>() as DWORD,
        );
    }
}

fn query_cursor_monitor_work_area_and_dpi() -> (RECT, u32) {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut work = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    let mut got_work = false;
    if !hmon.is_null() {
        let mut mi = MONITORINFO {
            cb_size: std::mem::size_of::<MONITORINFO>() as DWORD,
            rc_monitor: RECT::default(),
            rc_work: RECT::default(),
            dw_flags: 0,
        };
        if unsafe { GetMonitorInfoW(hmon, &mut mi) } != 0
            && mi.rc_work.right > mi.rc_work.left
            && mi.rc_work.bottom > mi.rc_work.top
        {
            work = mi.rc_work;
            got_work = true;
        }
    }
    if !got_work {
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                (&mut work as *mut RECT) as *mut c_void,
                0,
            );
        }
    }

    let mut dpi: u32 = 0;
    if !hmon.is_null()
        && let Some(get_mon_dpi) = resolve_get_dpi_for_monitor()
    {
        let mut dx: UINT = 0;
        let mut dy: UINT = 0;
        if unsafe { get_mon_dpi(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) } >= 0 && dx >= 72 {
            dpi = dx;
        }
    }
    if dpi == 0 {
        let screen_dc = unsafe { GetDC(ptr::null_mut()) };
        if !screen_dc.is_null() {
            let d = unsafe { GetDeviceCaps(screen_dc, LOGPIXELSX) };
            unsafe {
                let _ = ReleaseDC(ptr::null_mut(), screen_dc);
            }
            if d >= 72 {
                dpi = d as u32;
            }
        }
    }
    (
        work,
        if dpi == 0 {
            BASE_DPI
        } else {
            dpi.clamp(72, 480)
        },
    )
}

fn query_window_dpi(hwnd: HWND, fallback: u32) -> u32 {
    if !hwnd.is_null()
        && let Some(get_dpi) = resolve_get_dpi_for_window()
    {
        let d = unsafe { get_dpi(hwnd) };
        if d >= 72 {
            return d.clamp(72, 480);
        }
    }
    fallback.clamp(72, 480)
}

struct FontCache {
    dpi: u32,
    header_title: HFONT,
    metric_value: HFONT,
    brand_title: HFONT,
    card_title: HFONT,
    body: HFONT,
    body_semibold: HFONT,
    caption: HFONT,
    keycap: HFONT,
    fluent_icon: HFONT,
    has_fluent_glyphs: bool,
}

impl FontCache {
    fn new(hdc_probe: HDC, dpi: u32) -> Self {
        let mk = |face: &str, px: i32, weight: i32| -> HFONT {
            let wide = to_wide_z(face);
            unsafe {
                CreateFontW(
                    -scale_px(px, dpi),
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    DEFAULT_PITCH,
                    wide.as_ptr(),
                )
            }
        };

        let ui_face = "Yu Gothic UI";
        let fluent_icon = mk("Segoe Fluent Icons", 16, FW_NORMAL);
        let mut has_fluent_glyphs = false;
        if !fluent_icon.is_null() && !hdc_probe.is_null() {
            unsafe {
                let old = SelectObject(hdc_probe, fluent_icon as HGDIOBJ);
                let probe_glyph: [u16; 1] = [0xE713]; // Settings gear in Segoe Fluent Icons
                let mut idx: [u16; 1] = [0xFFFF];
                let res = GetGlyphIndicesW(
                    hdc_probe,
                    probe_glyph.as_ptr(),
                    1,
                    idx.as_mut_ptr(),
                    GGI_MARK_NONEXISTING_GLYPHS,
                );
                if res != 0xFFFF_FFFF && idx[0] != 0xFFFF && idx[0] != 0 {
                    has_fluent_glyphs = true;
                }
                let _ = SelectObject(hdc_probe, old);
            }
        }

        Self {
            dpi,
            header_title: mk(ui_face, 24, FW_SEMIBOLD),
            metric_value: mk(ui_face, 22, FW_BOLD),
            brand_title: mk(ui_face, 15, FW_SEMIBOLD),
            card_title: mk(ui_face, 14, FW_SEMIBOLD),
            body: mk(ui_face, 14, FW_NORMAL),
            body_semibold: mk(ui_face, 13, FW_SEMIBOLD),
            caption: mk(ui_face, 12, FW_NORMAL),
            keycap: mk("Consolas", 12, FW_MEDIUM),
            fluent_icon,
            has_fluent_glyphs,
        }
    }
}

impl Drop for FontCache {
    fn drop(&mut self) {
        for f in [
            self.header_title,
            self.metric_value,
            self.brand_title,
            self.card_title,
            self.body,
            self.body_semibold,
            self.caption,
            self.keycap,
            self.fluent_icon,
        ] {
            if !f.is_null() {
                unsafe {
                    let _ = DeleteObject(f as HGDIOBJ);
                }
            }
        }
    }
}

#[derive(Clone)]
struct InfoBanner {
    text: String,
    is_error: bool,
}

type TrayCallbackFn = Rc<dyn Fn(SettingsTrayEvent)>;

pub enum SettingsTrayEvent {
    RefreshTooltip,
    RequestDaemonExit,
}

struct SettingsWindowInner {
    hwnd: HWND,
    daemon_core: std::sync::Arc<std::sync::Mutex<halfcutd::DaemonCore>>,
    bound_endpoint: String,
    tray_cb: TrayCallbackFn,
    dpi: u32,
    palette: FluentPalette,
    page: SettingsPage,
    scroll_y: i32,
    hovered_action: Option<SettingsAction>,
    pressed_action: Option<SettingsAction>,
    tracking_mouse_leave: bool,
    banner: Option<InfoBanner>,
    fonts: Option<FontCache>,
    cached_badge_key: Option<(usize, u32)>,
    cached_badge_dib: Vec<u8>,
}

/// Controller owned by `TrayWindowState` managing the single modeless Fluent Settings window.
pub struct SettingsWindowController {
    inner: Rc<RefCell<SettingsWindowInner>>,
}

static SETTINGS_CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

fn settings_class_name() -> &'static [u16] {
    static NAME: OnceLock<Vec<u16>> = OnceLock::new();
    NAME.get_or_init(|| to_wide_z("HalfcutFluentSettingsWindow"))
}

impl SettingsWindowController {
    pub fn new(daemon: &RunningDaemon, tray_cb: impl Fn(SettingsTrayEvent) + 'static) -> Self {
        Self {
            inner: Rc::new(RefCell::new(SettingsWindowInner {
                hwnd: ptr::null_mut(),
                daemon_core: std::sync::Arc::clone(&daemon.core),
                bound_endpoint: daemon.bound_endpoint.clone(),
                tray_cb: Rc::new(tray_cb),
                dpi: BASE_DPI,
                palette: active_palette(),
                page: SettingsPage::Input,
                scroll_y: 0,
                hovered_action: None,
                pressed_action: None,
                tracking_mouse_leave: false,
                banner: None,
                fonts: None,
                cached_badge_key: None,
                cached_badge_dib: Vec::new(),
            })),
        }
    }

    pub fn destroy_if_open(&self) {
        let hwnd = self
            .inner
            .try_borrow()
            .map(|b| b.hwnd)
            .unwrap_or(ptr::null_mut());
        if !hwnd.is_null() && unsafe { IsWindow(hwnd) } != 0 {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    pub fn open_or_focus(&self, hicon: HICON) {
        let existing_hwnd = self
            .inner
            .try_borrow()
            .map(|b| b.hwnd)
            .unwrap_or(ptr::null_mut());
        if !existing_hwnd.is_null() && unsafe { IsWindow(existing_hwnd) } != 0 {
            unsafe {
                if IsIconic(existing_hwnd) != 0 {
                    let _ = ShowWindow(existing_hwnd, SW_RESTORE);
                } else {
                    let _ = ShowWindow(existing_hwnd, SW_SHOW);
                }
                let _ = BringWindowToTop(existing_hwnd);
                let _ = SetForegroundWindow(existing_hwnd);
                let _ = InvalidateRect(existing_hwnd, ptr::null(), 0);
            }
            return;
        }

        let hinst = unsafe { GetModuleHandleW(ptr::null()) };
        if !SETTINGS_CLASS_REGISTERED.load(Ordering::Acquire) {
            let wc = WNDCLASSEXW {
                cb_size: std::mem::size_of::<WNDCLASSEXW>() as UINT,
                style: 0,
                lpfn_wnd_proc: settings_wnd_proc,
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance: hinst,
                h_icon: hicon,
                h_cursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW_RES) },
                hbr_background: ptr::null_mut(),
                lpsz_menu_name: ptr::null(),
                lpsz_class_name: settings_class_name().as_ptr(),
                h_icon_sm: hicon,
            };
            unsafe {
                let _ = RegisterClassExW(&wc);
            }
            SETTINGS_CLASS_REGISTERED.store(true, Ordering::Release);
        }

        let (work, target_dpi) = query_cursor_monitor_work_area_and_dpi();
        let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
        let client_w = scale_px(SETTINGS_DEFAULT_WIDTH_PX, target_dpi);
        let client_h = scale_px(SETTINGS_DEFAULT_HEIGHT_PX, target_dpi);
        let mut win_rc = RECT {
            left: 0,
            top: 0,
            right: client_w,
            bottom: client_h,
        };
        unsafe {
            let _ = AdjustWindowRectEx(&mut win_rc, style, 0, 0);
        }
        let outer_w = (win_rc.right - win_rc.left).min((work.right - work.left).max(400));
        let outer_h = (win_rc.bottom - win_rc.top).min((work.bottom - work.top).max(320));
        let pos_x = work.left + ((work.right - work.left) - outer_w) / 2;
        let pos_y = work.top + ((work.bottom - work.top) - outer_h) / 2;

        let palette = active_palette();
        if let Ok(mut inner) = self.inner.try_borrow_mut() {
            inner.dpi = target_dpi;
            inner.palette = palette;
            inner.hovered_action = None;
            inner.pressed_action = None;
            inner.fonts = None;
        }

        let title = to_wide_z("Halfcut の設定");
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                settings_class_name().as_ptr(),
                title.as_ptr(),
                style,
                pos_x,
                pos_y,
                outer_w,
                outer_h,
                ptr::null_mut(),
                ptr::null_mut(),
                hinst,
                ptr::null_mut(),
            )
        };
        if hwnd.is_null() {
            return;
        }

        let boxed_rc: Box<Rc<RefCell<SettingsWindowInner>>> = Box::new(Rc::clone(&self.inner));
        let raw_ptr = Box::into_raw(boxed_rc) as isize;
        let actual_dpi = query_window_dpi(hwnd, target_dpi);
        if let Ok(mut inner) = self.inner.try_borrow_mut() {
            inner.hwnd = hwnd;
            inner.dpi = actual_dpi;
        }

        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw_ptr);
            if !hicon.is_null() {
                let _ = SendMessageW(hwnd, WM_SETICON, ICON_SMALL, hicon as isize);
                let _ = SendMessageW(hwnd, WM_SETICON, ICON_BIG, hicon as isize);
            }
            apply_win11_fluent_window_chrome(hwnd, &palette);
            let _ = SetTimer(
                hwnd,
                TIMER_ID_LIVE_REFRESH,
                LIVE_REFRESH_INTERVAL_MS,
                ptr::null(),
            );
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

impl SettingsWindowInner {
    fn snapshot_summary(&self) -> TrayStatusSummary {
        match self.daemon_core.lock() {
            Ok(guard) => guard.tray_summary(&self.bound_endpoint),
            Err(poisoned) => poisoned.into_inner().tray_summary(&self.bound_endpoint),
        }
    }

    fn layout_for_size(&self, cw: i32, ch: i32) -> SettingsLayout {
        SettingsLayout::compute(
            cw.max(1),
            ch.max(1),
            self.dpi,
            self.page,
            self.scroll_y,
            self.banner.is_some(),
        )
    }

    fn ensure_badge_dib(&mut self, size: usize, bg_color: COLORREF) {
        let dim = size.clamp(16, 64);
        let key = (dim, bg_color);
        if self.cached_badge_key == Some(key) && self.cached_badge_dib.len() == dim * dim * 4 {
            return;
        }
        let (pm_bgra, _) = render_halfcut_icon_bgra(dim);
        let (bg_r, bg_g, bg_b) = unpack_rgb(bg_color);
        let mut out = vec![0u8; dim * dim * 4];
        for i in 0..(dim * dim) {
            let off = i * 4;
            let pm_b = pm_bgra[off] as u32;
            let pm_g = pm_bgra[off + 1] as u32;
            let pm_r = pm_bgra[off + 2] as u32;
            let a = pm_bgra[off + 3] as u32;
            let inv_a = 255u32.saturating_sub(a);
            out[off] = (pm_b + (bg_b as u32 * inv_a + 127) / 255).min(255) as u8;
            out[off + 1] = (pm_g + (bg_g as u32 * inv_a + 127) / 255).min(255) as u8;
            out[off + 2] = (pm_r + (bg_r as u32 * inv_a + 127) / 255).min(255) as u8;
            out[off + 3] = 255;
        }
        self.cached_badge_key = Some(key);
        self.cached_badge_dib = out;
    }

    fn paint(&mut self, target_hdc: HDC, width: i32, height: i32) {
        if width <= 0 || height <= 0 {
            return;
        }

        let need_new_fonts = match &self.fonts {
            Some(f) => f.dpi != self.dpi,
            None => true,
        };
        if need_new_fonts {
            self.fonts = Some(FontCache::new(target_hdc, self.dpi));
        }

        let layout = SettingsLayout::compute(
            width,
            height,
            self.dpi,
            self.page,
            self.scroll_y,
            self.banner.is_some(),
        );
        self.scroll_y = layout.scroll_y;
        let summary = self.snapshot_summary();
        let pal = self.palette;

        let badge_dim = (layout.brand_icon_rect.width().max(16) as usize).clamp(16, 64);
        self.ensure_badge_dib(badge_dim, pal.nav_bg);

        let mem_dc = unsafe { CreateCompatibleDC(target_hdc) };
        if mem_dc.is_null() {
            return;
        }
        let mem_bmp = unsafe { CreateCompatibleBitmap(target_hdc, width, height) };
        if mem_bmp.is_null() {
            unsafe {
                let _ = DeleteDC(mem_dc);
            }
            return;
        }
        let old_bmp = unsafe { SelectObject(mem_dc, mem_bmp as HGDIOBJ) };
        unsafe {
            let _ = SetBkMode(mem_dc, TRANSPARENT);
        }

        self.render_scene(mem_dc, &layout, &summary, &pal, badge_dim);

        unsafe {
            let _ = BitBlt(target_hdc, 0, 0, width, height, mem_dc, 0, 0, SRCCOPY);
            let _ = SelectObject(mem_dc, old_bmp);
            let _ = DeleteObject(mem_bmp as HGDIOBJ);
            let _ = DeleteDC(mem_dc);
        }
    }

    fn render_scene(
        &self,
        hdc: HDC,
        layout: &SettingsLayout,
        summary: &TrayStatusSummary,
        pal: &FluentPalette,
        badge_dim: usize,
    ) {
        let Some(ref fonts) = self.fonts else {
            return;
        };
        let s = |px: i32| scale_px(px, layout.dpi);

        // 1. Base Fluent Canvas & Navigation Pane
        fill_rect(
            hdc,
            RectI32::new(0, 0, layout.client_w, layout.client_h),
            pal.window_bg,
        );
        fill_rect(hdc, layout.nav_rect, pal.nav_bg);

        // Brand Badge Icon (4x4 supersampled Halfcut emblem)
        if self.cached_badge_dib.len() == badge_dim * badge_dim * 4 {
            let bmi = BITMAPINFO {
                bmi_header: BITMAPINFOHEADER {
                    bi_size: std::mem::size_of::<BITMAPINFOHEADER>() as DWORD,
                    bi_width: badge_dim as i32,
                    bi_height: -(badge_dim as i32), // top-down
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: BI_RGB,
                    bi_size_image: self.cached_badge_dib.len() as DWORD,
                    bi_x_pels_per_meter: 0,
                    bi_y_pels_per_meter: 0,
                    bi_clr_used: 0,
                    bi_clr_important: 0,
                },
                bmi_colors: [0],
            };
            unsafe {
                let _ = StretchDIBits(
                    hdc,
                    layout.brand_icon_rect.left,
                    layout.brand_icon_rect.top,
                    layout.brand_icon_rect.width(),
                    layout.brand_icon_rect.height(),
                    0,
                    0,
                    badge_dim as i32,
                    badge_dim as i32,
                    self.cached_badge_dib.as_ptr() as *const c_void,
                    &bmi,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );
            }
        }
        draw_text(
            hdc,
            fonts.brand_title,
            pal.text_primary,
            "Halfcut",
            layout.brand_title_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        draw_text(
            hdc,
            fonts.caption,
            pal.text_secondary,
            &format!("v{} · 日本語 IME", summary.version),
            layout.brand_sub_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );

        // Navigation Items
        for item in &layout.nav_items {
            let act = SettingsAction::SelectPage(item.page);
            let is_active = self.page == item.page;
            let is_hover = self.hovered_action == Some(act);
            let is_pressed = self.pressed_action == Some(act);

            if is_active || is_hover || is_pressed {
                let fill = if is_active {
                    pal.nav_active_fill
                } else {
                    pal.nav_hover_fill
                };
                draw_round_rect(hdc, item.rect, s(6), fill, fill, 1);
            }
            if is_active {
                draw_round_rect(
                    hdc,
                    item.indicator_rect,
                    s(2).max(1),
                    pal.accent,
                    pal.accent,
                    1,
                );
            }

            let icon_box = RectI32::new(
                item.rect.left + s(14),
                item.rect.top,
                item.rect.left + s(38),
                item.rect.bottom,
            );
            let icon_color = if is_active {
                pal.accent
            } else {
                pal.text_secondary
            };
            if fonts.has_fluent_glyphs {
                draw_text(
                    hdc,
                    fonts.fluent_icon,
                    icon_color,
                    item.page.fluent_icon(),
                    icon_box,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            } else {
                draw_text(
                    hdc,
                    fonts.body_semibold,
                    icon_color,
                    item.page.fallback_icon(),
                    icon_box,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            }

            let label_box = RectI32::new(
                item.rect.left + s(44),
                item.rect.top,
                item.rect.right - s(10),
                item.rect.bottom,
            );
            draw_text(
                hdc,
                if is_active {
                    fonts.card_title
                } else {
                    fonts.body
                },
                pal.text_primary,
                item.page.nav_label(),
                label_box,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }

        // Left Rail Bottom Engine Status Pill
        draw_round_rect(
            hdc,
            layout.nav_status_rect,
            s(8),
            pal.card_bg,
            pal.card_border,
            1,
        );
        let dot_d = s(8);
        let dot_x = layout.nav_status_rect.left + s(12);
        let dot_y = layout.nav_status_rect.top + s(13);
        draw_circle(
            hdc,
            RectI32::new(dot_x, dot_y, dot_x + dot_d, dot_y + dot_d),
            pal.status_ok_text,
            pal.status_ok_text,
            1,
        );
        draw_text(
            hdc,
            fonts.body_semibold,
            pal.text_primary,
            "エンジン稼働中",
            RectI32::new(
                dot_x + dot_d + s(8),
                layout.nav_status_rect.top + s(7),
                layout.nav_status_rect.right - s(10),
                layout.nav_status_rect.top + s(27),
            ),
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let mode_summary = match summary.forced_input_mode {
            ForcedInputMode::Hiragana => "既定: ひらがな固定",
            ForcedInputMode::Katakana => "既定: カタカナ固定",
            ForcedInputMode::HalfKatakana => "既定: 半角ｶﾀｶﾅ固定",
            ForcedInputMode::Auto => match (summary.live_conversion, summary.auto_jpen) {
                (true, true) => "ライブ漢字 · 自動日英",
                (true, false) => "ライブ漢字変換",
                (false, true) => "手動変換 · 自動日英",
                (false, false) => "手動変換モード",
            },
        };
        draw_text(
            hdc,
            fonts.caption,
            pal.text_secondary,
            mode_summary,
            RectI32::new(
                layout.nav_status_rect.left + s(12),
                layout.nav_status_rect.top + s(30),
                layout.nav_status_rect.right - s(10),
                layout.nav_status_rect.bottom - s(6),
            ),
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );

        // 2. Scrollable Content Area (drawn first, then sticky top header masks any scrolled overflow!)
        for heading in &layout.headings {
            if heading.rect.bottom < layout.viewport_rect.top
                || heading.rect.top > layout.viewport_rect.bottom
            {
                continue;
            }
            draw_text(
                hdc,
                fonts.body_semibold,
                pal.text_primary,
                heading.title,
                heading.rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }

        // KPI Metric Tiles (Learning Page)
        for tile in &layout.metric_tiles {
            if tile.rect.bottom < layout.viewport_rect.top
                || tile.rect.top > layout.viewport_rect.bottom
            {
                continue;
            }
            draw_round_rect(hdc, tile.rect, s(8), pal.card_bg, pal.card_border, 1);
            draw_text(
                hdc,
                fonts.caption,
                pal.text_secondary,
                tile.label,
                RectI32::new(
                    tile.rect.left + s(16),
                    tile.rect.top + s(12),
                    tile.rect.right - s(12),
                    tile.rect.top + s(30),
                ),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            let value_str = match tile.kind {
                MetricKind::CommittedClauses => format!("{}", summary.committed_clauses),
                MetricKind::ZbtUpdates => format!("{}", summary.zbt_updates),
                MetricKind::UserLexiconEntries => format!("{} 語", summary.user_lexicon_entries),
            };
            draw_text(
                hdc,
                fonts.metric_value,
                pal.text_primary,
                &value_str,
                RectI32::new(
                    tile.rect.left + s(16),
                    tile.rect.top + s(32),
                    tile.rect.right - s(12),
                    tile.rect.bottom - s(10),
                ),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }

        // System About Card (System Page)
        if let Some(info_rc) = layout.system_info_card_rect
            && info_rc.bottom >= layout.viewport_rect.top
            && info_rc.top <= layout.viewport_rect.bottom
        {
            draw_round_rect(hdc, info_rc, s(8), pal.card_bg, pal.card_border, 1);
            let state_mib = (summary.state_bytes as f64) / (1024.0 * 1024.0);
            let rows = [
                (
                    "バージョン",
                    format!("Halfcut Japanese IME v{}", summary.version),
                    false,
                ),
                ("推論プリセット", summary.preset.clone(), false),
                ("モデルパス", summary.model_path.clone(), true),
                (
                    "常駐メモリ / IPC",
                    format!(
                        "{state_mib:.2} MiB (O(1) 定数状態)  ·  {}",
                        summary.endpoint
                    ),
                    false,
                ),
            ];
            let row_h = info_rc.height() / 4;
            for (idx, (k, v, is_path)) in rows.iter().enumerate() {
                let ry = info_rc.top + (idx as i32) * row_h;
                if idx > 0 {
                    fill_rect(
                        hdc,
                        RectI32::new(info_rc.left + s(16), ry, info_rc.right - s(16), ry + 1),
                        pal.divider,
                    );
                }
                draw_text(
                    hdc,
                    fonts.body_semibold,
                    pal.text_secondary,
                    k,
                    RectI32::new(info_rc.left + s(18), ry, info_rc.left + s(160), ry + row_h),
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                let flags = DT_RIGHT
                    | DT_VCENTER
                    | DT_SINGLELINE
                    | DT_NOPREFIX
                    | if *is_path {
                        DT_PATH_ELLIPSIS
                    } else {
                        DT_END_ELLIPSIS
                    };
                draw_text(
                    hdc,
                    fonts.body,
                    pal.text_primary,
                    v,
                    RectI32::new(info_rc.left + s(166), ry, info_rc.right - s(18), ry + row_h),
                    flags,
                );
            }
        }

        // Shortcut Keycap Rows (Shortcuts Page)
        for row in &layout.shortcut_rows {
            if row.rect.bottom < layout.viewport_rect.top
                || row.rect.top > layout.viewport_rect.bottom
            {
                continue;
            }
            draw_round_rect(hdc, row.rect, s(8), pal.card_bg, pal.card_border, 1);

            // Draw keycap badges aligned from the right edge
            let mut key_right = row.rect.right - s(16);
            let cap_h = s(26);
            let cap_top = row.rect.top + (row.rect.height() - cap_h) / 2;
            for key_label in row.keys.iter().rev() {
                let text_w = measure_text_width(hdc, fonts.keycap, key_label);
                let cap_w = (text_w + s(18)).max(s(36));
                let cap_rc = RectI32::new(key_right - cap_w, cap_top, key_right, cap_top + cap_h);
                // Bottom 2px keycap bevel shadow + face
                draw_round_rect(
                    hdc,
                    RectI32::new(cap_rc.left, cap_rc.top + 1, cap_rc.right, cap_rc.bottom + 1),
                    s(5),
                    pal.keycap_border,
                    pal.keycap_border,
                    1,
                );
                draw_round_rect(hdc, cap_rc, s(5), pal.keycap_bg, pal.keycap_border, 1);
                draw_text(
                    hdc,
                    fonts.keycap,
                    pal.text_primary,
                    key_label,
                    cap_rc,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                key_right = cap_rc.left - s(6);
            }

            let text_right = (key_right - s(12)).max(row.rect.left + s(80));
            draw_text(
                hdc,
                fonts.card_title,
                pal.text_primary,
                row.title,
                RectI32::new(
                    row.rect.left + s(18),
                    row.rect.top + s(7),
                    text_right,
                    row.rect.top + s(28),
                ),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            draw_text(
                hdc,
                fonts.caption,
                pal.text_secondary,
                row.description,
                RectI32::new(
                    row.rect.left + s(18),
                    row.rect.top + s(28),
                    text_right,
                    row.rect.bottom - s(6),
                ),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        }

        // Standard WinUI 3 SettingsCards
        for card in &layout.cards {
            if card.rect.bottom < layout.viewport_rect.top
                || card.rect.top > layout.viewport_rect.bottom
            {
                continue;
            }
            let card_hovered = matches!(
                &card.body,
                CardBody::Toggle { action, .. } if self.hovered_action == Some(*action)
            );
            let card_fill = if card_hovered {
                pal.card_hover_bg
            } else {
                pal.card_bg
            };
            draw_round_rect(hdc, card.rect, s(8), card_fill, pal.card_border, 1);

            // Card leading icon
            let header_h = s(68);
            let icon_box = RectI32::new(
                card.rect.left + s(16),
                card.rect.top,
                card.rect.left + s(44),
                card.rect.top + header_h,
            );
            if fonts.has_fluent_glyphs {
                draw_text(
                    hdc,
                    fonts.fluent_icon,
                    pal.text_primary,
                    card.fluent_icon,
                    icon_box,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            } else {
                draw_text(
                    hdc,
                    fonts.card_title,
                    pal.accent,
                    card.fallback_icon,
                    icon_box,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            }

            let right_limit = match &card.body {
                CardBody::Toggle { label_rect, .. } => label_rect.left - s(12),
                CardBody::ModeSegments { .. } => card.rect.right - s(18),
                CardBody::Buttons { buttons } => buttons
                    .first()
                    .map(|b| b.rect.left - s(14))
                    .unwrap_or(card.rect.right - s(18)),
            };
            let text_left = card.rect.left + s(52);
            let text_right = right_limit.max(text_left + s(80));
            draw_text(
                hdc,
                fonts.card_title,
                pal.text_primary,
                card.title,
                RectI32::new(
                    text_left,
                    card.rect.top + s(12),
                    text_right,
                    card.rect.top + s(34),
                ),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            draw_text(
                hdc,
                fonts.caption,
                pal.text_secondary,
                card.subtitle,
                RectI32::new(
                    text_left,
                    card.rect.top + s(34),
                    text_right,
                    card.rect.top + s(56),
                ),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );

            match &card.body {
                CardBody::Toggle {
                    id,
                    track_rect,
                    label_rect,
                    action,
                } => {
                    let is_on = match id {
                        ToggleId::LiveConversion => summary.live_conversion,
                        ToggleId::AutoJpEn => summary.auto_jpen,
                    };
                    let is_hover = self.hovered_action == Some(*action);
                    let is_press = self.pressed_action == Some(*action);

                    draw_text(
                        hdc,
                        fonts.body,
                        pal.text_primary,
                        if is_on { "オン" } else { "オフ" },
                        *label_rect,
                        DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );

                    let (track_fill, track_border, knob_color) = if is_on {
                        let fill = if is_press {
                            pal.accent_pressed
                        } else if is_hover {
                            pal.accent_hover
                        } else {
                            pal.accent
                        };
                        (fill, fill, pal.on_accent_text)
                    } else {
                        let fill = if is_hover {
                            pal.ctrl_hover_bg
                        } else {
                            pal.toggle_off_fill
                        };
                        (fill, pal.toggle_off_border, pal.toggle_off_knob)
                    };
                    let radius = track_rect.height() / 2;
                    draw_round_rect(hdc, *track_rect, radius, track_fill, track_border, 1);

                    // Authentic WinUI 3 thumb dynamics: 12px idle -> 14px hover -> 10px press
                    let knob_d = if is_press {
                        s(10)
                    } else if is_hover {
                        s(14)
                    } else {
                        s(12)
                    }
                    .max(6);
                    let margin = (track_rect.height() - knob_d) / 2;
                    let knob_x = if is_on {
                        track_rect.right - margin - knob_d
                    } else {
                        track_rect.left + margin
                    };
                    let knob_y = track_rect.top + margin;
                    draw_circle(
                        hdc,
                        RectI32::new(knob_x, knob_y, knob_x + knob_d, knob_y + knob_d),
                        knob_color,
                        knob_color,
                        1,
                    );
                }
                CardBody::ModeSegments {
                    well_rect,
                    segments,
                } => {
                    draw_round_rect(
                        hdc,
                        *well_rect,
                        s(6),
                        pal.segment_well_bg,
                        pal.card_border,
                        1,
                    );
                    for seg in segments {
                        let active = summary.forced_input_mode == seg.mode;
                        let hover = self.hovered_action == Some(seg.action);
                        let press = self.pressed_action == Some(seg.action);
                        if active {
                            let fill = if press {
                                pal.accent_pressed
                            } else if hover {
                                pal.accent_hover
                            } else {
                                pal.accent
                            };
                            draw_round_rect(hdc, seg.rect, s(5), fill, fill, 1);
                            draw_text(
                                hdc,
                                fonts.body_semibold,
                                pal.on_accent_text,
                                seg.label,
                                seg.rect,
                                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                            );
                        } else {
                            if hover || press {
                                let fill = if press {
                                    pal.ctrl_pressed_bg
                                } else {
                                    pal.ctrl_hover_bg
                                };
                                draw_round_rect(hdc, seg.rect, s(5), fill, pal.ctrl_border, 1);
                            }
                            draw_text(
                                hdc,
                                fonts.body,
                                pal.text_primary,
                                seg.label,
                                seg.rect,
                                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                            );
                        }
                    }
                }
                CardBody::Buttons { buttons } => {
                    for btn in buttons {
                        let hover = self.hovered_action == Some(btn.action);
                        let press = self.pressed_action == Some(btn.action);
                        let (fill, border, fg) = match btn.role {
                            ButtonRole::Primary => {
                                let f = if press {
                                    pal.accent_pressed
                                } else if hover {
                                    pal.accent_hover
                                } else {
                                    pal.accent
                                };
                                (f, f, pal.on_accent_text)
                            }
                            ButtonRole::Secondary => {
                                let f = if press {
                                    pal.ctrl_pressed_bg
                                } else if hover {
                                    pal.ctrl_hover_bg
                                } else {
                                    pal.ctrl_bg
                                };
                                (f, pal.ctrl_border, pal.text_primary)
                            }
                            ButtonRole::Danger => {
                                let f = if hover || press {
                                    pal.danger_hover_bg
                                } else {
                                    pal.danger_bg
                                };
                                (f, pal.danger_border, pal.danger_text)
                            }
                        };
                        draw_round_rect(hdc, btn.rect, s(6), fill, border, 1);
                        draw_text(
                            hdc,
                            fonts.body_semibold,
                            fg,
                            btn.label,
                            btn.rect,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                    }
                }
            }
        }

        // 3. Mask above & below viewport so scrolled cards clip cleanly under the sticky page header
        fill_rect(
            hdc,
            RectI32::new(
                layout.nav_rect.right,
                0,
                layout.client_w,
                layout.viewport_rect.top,
            ),
            pal.window_bg,
        );
        if layout.viewport_rect.bottom < layout.client_h {
            fill_rect(
                hdc,
                RectI32::new(
                    layout.nav_rect.right,
                    layout.viewport_rect.bottom,
                    layout.client_w,
                    layout.client_h,
                ),
                pal.window_bg,
            );
        }

        // Sticky Page Header & Optional WinUI 3 InfoBar
        draw_text(
            hdc,
            fonts.header_title,
            pal.text_primary,
            self.page.page_title(),
            layout.header_title_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        draw_text(
            hdc,
            fonts.caption,
            pal.text_secondary,
            self.page.page_subtitle(),
            layout.header_sub_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );

        if let (Some(banner), Some(b_rc), Some(close_rc)) =
            (&self.banner, layout.banner_rect, layout.banner_close_rect)
        {
            let (bg, border, fg, prefix) = if banner.is_error {
                (
                    pal.status_err_bg,
                    pal.status_err_border,
                    pal.status_err_text,
                    "⚠ ",
                )
            } else {
                (
                    pal.status_ok_bg,
                    pal.status_ok_border,
                    pal.status_ok_text,
                    "✓ ",
                )
            };
            draw_round_rect(hdc, b_rc, s(6), bg, border, 1);
            draw_text(
                hdc,
                fonts.body_semibold,
                fg,
                &format!("{prefix}{}", banner.text),
                RectI32::new(
                    b_rc.left + s(14),
                    b_rc.top,
                    close_rc.left - s(8),
                    b_rc.bottom,
                ),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            if self.hovered_action == Some(SettingsAction::DismissBanner) {
                draw_round_rect(hdc, close_rc, s(4), pal.ctrl_hover_bg, border, 1);
            }
            draw_text(
                hdc,
                fonts.body_semibold,
                fg,
                "×",
                close_rc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }

        // Scrollbar thumb when scrollable
        if let Some(sb) = layout.scrollbar_thumb_rect {
            draw_round_rect(
                hdc,
                sb,
                (sb.width() / 2).max(1),
                pal.scrollbar_thumb,
                pal.scrollbar_thumb,
                1,
            );
        }
    }
}

fn fill_rect(hdc: HDC, rc: RectI32, color: COLORREF) {
    if rc.right <= rc.left || rc.bottom <= rc.top {
        return;
    }
    let wrc = RECT::from(rc);
    unsafe {
        let brush = CreateSolidBrush(color);
        if !brush.is_null() {
            let _ = FillRect(hdc, &wrc, brush);
            let _ = DeleteObject(brush as HGDIOBJ);
        }
    }
}

fn draw_round_rect(
    hdc: HDC,
    rc: RectI32,
    radius: i32,
    fill: COLORREF,
    border: COLORREF,
    border_w: i32,
) {
    if rc.right <= rc.left || rc.bottom <= rc.top {
        return;
    }
    let diam = (radius.max(1)) * 2;
    unsafe {
        let brush = CreateSolidBrush(fill);
        let pen = CreatePen(PS_SOLID, border_w.max(1), border);
        let old_b = SelectObject(hdc, brush as HGDIOBJ);
        let old_p = SelectObject(hdc, pen as HGDIOBJ);
        let _ = RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, diam, diam);
        let _ = SelectObject(hdc, old_p);
        let _ = SelectObject(hdc, old_b);
        if !pen.is_null() {
            let _ = DeleteObject(pen as HGDIOBJ);
        }
        if !brush.is_null() {
            let _ = DeleteObject(brush as HGDIOBJ);
        }
    }
}

fn draw_circle(hdc: HDC, rc: RectI32, fill: COLORREF, border: COLORREF, border_w: i32) {
    if rc.right <= rc.left || rc.bottom <= rc.top {
        return;
    }
    unsafe {
        let brush = CreateSolidBrush(fill);
        let pen = CreatePen(PS_SOLID, border_w.max(1), border);
        let old_b = SelectObject(hdc, brush as HGDIOBJ);
        let old_p = SelectObject(hdc, pen as HGDIOBJ);
        let _ = Ellipse(hdc, rc.left, rc.top, rc.right, rc.bottom);
        let _ = SelectObject(hdc, old_p);
        let _ = SelectObject(hdc, old_b);
        if !pen.is_null() {
            let _ = DeleteObject(pen as HGDIOBJ);
        }
        if !brush.is_null() {
            let _ = DeleteObject(brush as HGDIOBJ);
        }
    }
}

fn draw_text(hdc: HDC, font: HFONT, color: COLORREF, text: &str, rc: RectI32, flags: UINT) {
    if text.is_empty() || rc.right <= rc.left || rc.bottom <= rc.top {
        return;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut wrc = RECT::from(rc);
    unsafe {
        let old_f = if !font.is_null() {
            SelectObject(hdc, font as HGDIOBJ)
        } else {
            ptr::null_mut()
        };
        let _ = SetTextColor(hdc, color);
        let _ = DrawTextW(hdc, wide.as_ptr(), wide.len() as i32, &mut wrc, flags);
        if !old_f.is_null() {
            let _ = SelectObject(hdc, old_f);
        }
    }
}

fn measure_text_width(hdc: HDC, font: HFONT, text: &str) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut wrc = RECT {
        left: 0,
        top: 0,
        right: 1000,
        bottom: 100,
    };
    unsafe {
        let old_f = if !font.is_null() {
            SelectObject(hdc, font as HGDIOBJ)
        } else {
            ptr::null_mut()
        };
        let _ = DrawTextW(
            hdc,
            wide.as_ptr(),
            wide.len() as i32,
            &mut wrc,
            DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
        );
        if !old_f.is_null() {
            let _ = SelectObject(hdc, old_f);
        }
    }
    (wrc.right - wrc.left).max(0)
}

fn client_dimensions(hwnd: HWND) -> (i32, i32) {
    let mut rc = RECT::default();
    if !hwnd.is_null() {
        unsafe {
            let _ = GetClientRect(hwnd, &mut rc);
        }
    }
    ((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(1))
}

/// Launches File Explorer on a detached background thread with a `NULL` parent `HWND` so Windows
/// Shell never pumps re-entrant Win32 messages onto `halfcutd`'s UI thread.
fn spawn_open_folder_detached(dir: PathBuf) {
    let _ = thread::Builder::new()
        .name("halfcut-open-dir".to_string())
        .spawn(move || {
            if Command::new("explorer.exe").arg(&dir).spawn().is_err() {
                let op = to_wide_z("open");
                let target = to_wide_z(&dir.to_string_lossy());
                unsafe {
                    let _ = ShellExecuteW(
                        ptr::null_mut(),
                        op.as_ptr(),
                        target.as_ptr(),
                        ptr::null(),
                        ptr::null(),
                        SW_SHOWNORMAL,
                    );
                }
            }
        });
}

/// Launches Notepad (or default editor fallback) on a detached background thread so `.tsv`
/// user lexicon files open immediately without `OpenWith.exe` unassociated-extension prompts
/// or re-entrant `ShellExecuteW(hwnd, ...)` UI message-pump crashes.
fn spawn_open_lexicon_detached(file: PathBuf) {
    let _ = thread::Builder::new()
        .name("halfcut-open-lexicon".to_string())
        .spawn(move || {
            if Command::new("notepad.exe").arg(&file).spawn().is_err() {
                let op = to_wide_z("open");
                let target = to_wide_z(&file.to_string_lossy());
                unsafe {
                    let _ = ShellExecuteW(
                        ptr::null_mut(),
                        op.as_ptr(),
                        target.as_ptr(),
                        ptr::null(),
                        ptr::null(),
                        SW_SHOWNORMAL,
                    );
                }
            }
        });
}

/// Re-entrancy-safe action dispatcher: mutates in-memory `SettingsWindowInner` fields inside a
/// short `try_borrow_mut()` block and drops the borrow guard **before** invoking any Win32 APIs,
/// tray notifications, or external process spawns.
fn dispatch_action(
    rc_handle: &Rc<RefCell<SettingsWindowInner>>,
    hwnd: HWND,
    action: SettingsAction,
) {
    let mut need_invalidate = false;
    let mut start_banner_timer = false;
    let mut stop_banner_timer = false;
    let mut tray_event: Option<(TrayCallbackFn, SettingsTrayEvent)> = None;
    let mut destroy_window = false;
    let mut open_folder: Option<PathBuf> = None;
    let mut open_lexicon: Option<PathBuf> = None;

    {
        let Ok(mut inner) = rc_handle.try_borrow_mut() else {
            return;
        };
        let put_banner = |inner: &mut SettingsWindowInner,
                          text: String,
                          is_error: bool,
                          start_timer: &mut bool,
                          inv: &mut bool| {
            inner.banner = Some(InfoBanner { text, is_error });
            *start_timer = true;
            *inv = true;
        };

        match action {
            SettingsAction::SelectPage(next_page) => {
                if inner.page != next_page {
                    inner.page = next_page;
                    inner.scroll_y = 0;
                    inner.hovered_action = None;
                    need_invalidate = true;
                }
            }
            SettingsAction::ToggleLiveConversion => {
                if let Ok(mut guard) = inner.daemon_core.lock() {
                    let next = !guard.is_live_conversion();
                    guard.set_live_conversion(next);
                }
                tray_event = Some((Rc::clone(&inner.tray_cb), SettingsTrayEvent::RefreshTooltip));
                need_invalidate = true;
            }
            SettingsAction::ToggleAutoJpEn => {
                if let Ok(mut guard) = inner.daemon_core.lock() {
                    let next = !guard.is_auto_jpen();
                    guard.set_auto_jpen(next);
                }
                tray_event = Some((Rc::clone(&inner.tray_cb), SettingsTrayEvent::RefreshTooltip));
                need_invalidate = true;
            }
            SettingsAction::SetForcedMode(mode) => {
                if let Ok(mut guard) = inner.daemon_core.lock() {
                    guard.set_forced_input_mode(mode);
                }
                tray_event = Some((Rc::clone(&inner.tray_cb), SettingsTrayEvent::RefreshTooltip));
                need_invalidate = true;
            }
            SettingsAction::ResetSession => {
                if let Ok(mut guard) = inner.daemon_core.lock() {
                    let _ = guard.handle_request(IpcRequest::ResetSession);
                }
                tray_event = Some((Rc::clone(&inner.tray_cb), SettingsTrayEvent::RefreshTooltip));
                put_banner(
                    &mut inner,
                    "変換セッションの入力文脈キャッシュをリセットしました".to_string(),
                    false,
                    &mut start_banner_timer,
                    &mut need_invalidate,
                );
            }
            SettingsAction::SaveZbtDelta => {
                let res = match inner.daemon_core.lock() {
                    Ok(guard) => guard.flush_user_delta(),
                    Err(poisoned) => poisoned.into_inner().flush_user_delta(),
                };
                match res {
                    Ok(path) => put_banner(
                        &mut inner,
                        format!("ZBT 学習データを保存しました ({})", path.display()),
                        false,
                        &mut start_banner_timer,
                        &mut need_invalidate,
                    ),
                    Err(err) => put_banner(
                        &mut inner,
                        format!("ZBT 保存エラー: {err}"),
                        true,
                        &mut start_banner_timer,
                        &mut need_invalidate,
                    ),
                }
            }
            SettingsAction::ReloadUserLexicon => {
                let res = match inner.daemon_core.lock() {
                    Ok(mut guard) => guard.reload_user_lexicon_from_disk(),
                    Err(poisoned) => poisoned.into_inner().reload_user_lexicon_from_disk(),
                };
                match res {
                    Ok(count) => put_banner(
                        &mut inner,
                        format!("ユーザー学習辞書を再読み込みしました（登録 {count} 語）"),
                        false,
                        &mut start_banner_timer,
                        &mut need_invalidate,
                    ),
                    Err(err) => put_banner(
                        &mut inner,
                        format!("辞書の再読み込みに失敗しました: {err}"),
                        true,
                        &mut start_banner_timer,
                        &mut need_invalidate,
                    ),
                }
            }
            SettingsAction::OpenDataFolder => {
                let dir_opt = match inner.daemon_core.lock() {
                    Ok(guard) => guard.user_data_dir(),
                    Err(poisoned) => poisoned.into_inner().user_data_dir(),
                };
                if let Some(dir) = dir_opt {
                    let _ = std::fs::create_dir_all(&dir);
                    open_folder = Some(dir);
                } else {
                    put_banner(
                        &mut inner,
                        "ユーザーデータフォルダを特定できませんでした".to_string(),
                        true,
                        &mut start_banner_timer,
                        &mut need_invalidate,
                    );
                }
            }
            SettingsAction::OpenUserLexicon => {
                let lex_res = match inner.daemon_core.lock() {
                    Ok(guard) => guard.ensure_user_lexicon_file(),
                    Err(poisoned) => poisoned.into_inner().ensure_user_lexicon_file(),
                };
                match lex_res {
                    Ok(path) => {
                        open_lexicon = Some(path);
                        put_banner(
                            &mut inner,
                            "メモ帳で辞書を開きました。保存後に「再読込」を押すと即時反映されます"
                                .to_string(),
                            false,
                            &mut start_banner_timer,
                            &mut need_invalidate,
                        );
                    }
                    Err(err) => put_banner(
                        &mut inner,
                        err,
                        true,
                        &mut start_banner_timer,
                        &mut need_invalidate,
                    ),
                }
            }
            SettingsAction::ReloadModel => {
                let res = match inner.daemon_core.lock() {
                    Ok(mut guard) => {
                        let _ = guard.reload_user_lexicon_from_disk();
                        guard.reload_default_or_current()
                    }
                    Err(poisoned) => {
                        let mut g = poisoned.into_inner();
                        let _ = g.reload_user_lexicon_from_disk();
                        g.reload_default_or_current()
                    }
                };
                tray_event = Some((Rc::clone(&inner.tray_cb), SettingsTrayEvent::RefreshTooltip));
                match res {
                    Ok(preset) => put_banner(
                        &mut inner,
                        format!("モデルと辞書を再読み込みしました ({preset})"),
                        false,
                        &mut start_banner_timer,
                        &mut need_invalidate,
                    ),
                    Err(err) => put_banner(
                        &mut inner,
                        format!("再読み込み失敗: {err}"),
                        true,
                        &mut start_banner_timer,
                        &mut need_invalidate,
                    ),
                }
            }
            SettingsAction::ExitDaemon => {
                destroy_window = true;
                tray_event = Some((
                    Rc::clone(&inner.tray_cb),
                    SettingsTrayEvent::RequestDaemonExit,
                ));
            }
            SettingsAction::DismissBanner => {
                inner.banner = None;
                stop_banner_timer = true;
                need_invalidate = true;
            }
        }
    } // <-- `inner` borrow guard dropped here BEFORE any Win32 / tray / process side effects!

    if let Some(dir) = open_folder {
        spawn_open_folder_detached(dir);
    }
    if let Some(file) = open_lexicon {
        spawn_open_lexicon_detached(file);
    }
    if start_banner_timer && !hwnd.is_null() {
        unsafe {
            let _ = SetTimer(
                hwnd,
                TIMER_ID_BANNER_DISMISS,
                BANNER_DISMISS_MS,
                ptr::null(),
            );
        }
    }
    if stop_banner_timer && !hwnd.is_null() {
        unsafe {
            let _ = KillTimer(hwnd, TIMER_ID_BANNER_DISMISS);
        }
    }
    if need_invalidate && !hwnd.is_null() {
        unsafe {
            let _ = InvalidateRect(hwnd, ptr::null(), 0);
        }
    }
    if destroy_window && !hwnd.is_null() {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
    if let Some((cb, ev)) = tray_event {
        cb(ev);
    }
}

#[inline]
fn decode_mouse_xy(l_param: LPARAM) -> (i32, i32) {
    let raw = l_param as u32;
    let x = (raw & 0xFFFF) as i16 as i32;
    let y = ((raw >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: UINT,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    let raw_ptr =
        unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Rc<RefCell<SettingsWindowInner>> };
    if raw_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) };
    }
    let rc_handle: Rc<RefCell<SettingsWindowInner>> = unsafe { Rc::clone(&*raw_ptr) };

    match msg {
        WM_ERASEBKGND => 1,
        WM_GETMINMAXINFO => {
            let dpi = rc_handle.try_borrow().map(|b| b.dpi).unwrap_or(BASE_DPI);
            let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
            let mut min_rc = RECT {
                left: 0,
                top: 0,
                right: scale_px(SETTINGS_MIN_WIDTH_PX, dpi),
                bottom: scale_px(SETTINGS_MIN_HEIGHT_PX, dpi),
            };
            unsafe {
                let _ = AdjustWindowRectEx(&mut min_rc, style, 0, 0);
            }
            if l_param != 0 {
                let mmi = unsafe { &mut *(l_param as *mut MINMAXINFO) };
                mmi.pt_min_track_size.x = min_rc.right - min_rc.left;
                mmi.pt_min_track_size.y = min_rc.bottom - min_rc.top;
            }
            0
        }
        WM_DPICHANGED => {
            let new_dpi = ((w_param as u32) & 0xFFFF).clamp(72, 480);
            if let Ok(mut inner) = rc_handle.try_borrow_mut() {
                inner.dpi = new_dpi;
                inner.fonts = None;
                inner.cached_badge_key = None;
            }
            if l_param != 0 {
                let suggested = unsafe { &*(l_param as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        ptr::null_mut(),
                        suggested.left,
                        suggested.top,
                        suggested.right - suggested.left,
                        suggested.bottom - suggested.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            unsafe {
                let _ = InvalidateRect(hwnd, ptr::null(), 0);
            }
            0
        }
        WM_SETTINGCHANGE => {
            let next_pal = active_palette();
            let mut changed = false;
            if let Ok(mut inner) = rc_handle.try_borrow_mut()
                && inner.palette != next_pal
            {
                inner.palette = next_pal;
                inner.cached_badge_key = None;
                changed = true;
            }
            if changed {
                apply_win11_fluent_window_chrome(hwnd, &next_pal);
                unsafe {
                    let _ = InvalidateRect(hwnd, ptr::null(), 0);
                }
            }
            0
        }
        WM_SIZE => {
            unsafe {
                let _ = InvalidateRect(hwnd, ptr::null(), 0);
            }
            0
        }
        WM_PAINT => {
            let (cw, ch) = client_dimensions(hwnd);
            let mut ps = PAINTSTRUCT {
                hdc: ptr::null_mut(),
                f_erase: 0,
                rc_paint: RECT::default(),
                f_restore: 0,
                f_inc_update: 0,
                rgb_reserved: [0u8; 32],
            };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            if !hdc.is_null()
                && let Ok(mut inner) = rc_handle.try_borrow_mut()
            {
                inner.paint(hdc, cw, ch);
            }
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            0
        }
        WM_SETCURSOR => {
            let hit_area = (l_param & 0xFFFF) as i16;
            if hit_area == HTCLIENT {
                let is_interactive = rc_handle
                    .try_borrow()
                    .map(|b| b.hovered_action.is_some())
                    .unwrap_or(false);
                let cursor_res = if is_interactive {
                    IDC_HAND_RES
                } else {
                    IDC_ARROW_RES
                };
                unsafe {
                    let hcur = LoadCursorW(ptr::null_mut(), cursor_res);
                    let _ = SetCursor(hcur);
                }
                return 1;
            }
            unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) }
        }
        WM_MOUSEMOVE => {
            let (x, y) = decode_mouse_xy(l_param);
            let (cw, ch) = client_dimensions(hwnd);
            let mut need_track_leave = false;
            let mut need_repaint = false;
            if let Ok(mut inner) = rc_handle.try_borrow_mut() {
                if !inner.tracking_mouse_leave {
                    inner.tracking_mouse_leave = true;
                    need_track_leave = true;
                }
                let hit = inner.layout_for_size(cw, ch).hit_test(x, y);
                if inner.hovered_action != hit {
                    inner.hovered_action = hit;
                    need_repaint = true;
                }
            }
            if need_track_leave {
                let mut tme = TRACKMOUSEEVENT {
                    cb_size: std::mem::size_of::<TRACKMOUSEEVENT>() as DWORD,
                    dw_flags: TME_LEAVE,
                    hwnd_track: hwnd,
                    dw_hover_time: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
            }
            if need_repaint {
                unsafe {
                    let _ = InvalidateRect(hwnd, ptr::null(), 0);
                }
            }
            0
        }
        WM_MOUSELEAVE => {
            let mut need_repaint = false;
            if let Ok(mut inner) = rc_handle.try_borrow_mut() {
                inner.tracking_mouse_leave = false;
                if inner.hovered_action.is_some() {
                    inner.hovered_action = None;
                    need_repaint = true;
                }
            }
            if need_repaint {
                unsafe {
                    let _ = InvalidateRect(hwnd, ptr::null(), 0);
                }
            }
            0
        }
        WM_LBUTTONDOWN => {
            let (x, y) = decode_mouse_xy(l_param);
            let (cw, ch) = client_dimensions(hwnd);
            let mut capture = false;
            if let Ok(mut inner) = rc_handle.try_borrow_mut() {
                let hit = inner.layout_for_size(cw, ch).hit_test(x, y);
                inner.pressed_action = hit;
                capture = hit.is_some();
            }
            if capture {
                unsafe {
                    let _ = SetCapture(hwnd);
                    let _ = InvalidateRect(hwnd, ptr::null(), 0);
                }
            }
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = decode_mouse_xy(l_param);
            unsafe {
                let _ = ReleaseCapture();
            }
            let (cw, ch) = client_dimensions(hwnd);
            let mut need_repaint = false;
            let activated = if let Ok(mut inner) = rc_handle.try_borrow_mut() {
                let hit = inner.layout_for_size(cw, ch).hit_test(x, y);
                inner.hovered_action = hit;
                let pressed = inner.pressed_action.take();
                if pressed.is_some() && pressed == hit {
                    hit
                } else {
                    need_repaint = true;
                    None
                }
            } else {
                None
            };
            if need_repaint {
                unsafe {
                    let _ = InvalidateRect(hwnd, ptr::null(), 0);
                }
            }
            if let Some(action) = activated {
                dispatch_action(&rc_handle, hwnd, action);
            }
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((w_param as u32 >> 16) & 0xFFFF) as i16 as i32;
            if delta != 0 {
                let (cw, ch) = client_dimensions(hwnd);
                let mut changed = false;
                if let Ok(mut inner) = rc_handle.try_borrow_mut() {
                    let step = scale_px(48, inner.dpi);
                    let next_scroll = inner.scroll_y - (delta * step) / WHEEL_DELTA;
                    let max_s = inner.layout_for_size(cw, ch).max_scroll_y;
                    let clamped = next_scroll.clamp(0, max_s);
                    if clamped != inner.scroll_y {
                        inner.scroll_y = clamped;
                        changed = true;
                    }
                }
                if changed {
                    unsafe {
                        let _ = InvalidateRect(hwnd, ptr::null(), 0);
                    }
                }
            }
            0
        }
        WM_KEYDOWN => {
            let ctrl_down = unsafe { GetKeyState(VK_CONTROL) } < 0;
            match w_param {
                VK_ESCAPE => unsafe {
                    let _ = DestroyWindow(hwnd);
                },
                VK_F5 => unsafe {
                    let _ = InvalidateRect(hwnd, ptr::null(), 0);
                },
                VK_UP if ctrl_down => {
                    if let Ok(b) = rc_handle.try_borrow() {
                        let next = SettingsPage::from_index((b.page.index() + 3) % 4);
                        drop(b);
                        dispatch_action(&rc_handle, hwnd, SettingsAction::SelectPage(next));
                    }
                }
                VK_DOWN if ctrl_down => {
                    if let Ok(b) = rc_handle.try_borrow() {
                        let next = SettingsPage::from_index((b.page.index() + 1) % 4);
                        drop(b);
                        dispatch_action(&rc_handle, hwnd, SettingsAction::SelectPage(next));
                    }
                }
                0x31..=0x34 if ctrl_down => {
                    let next = SettingsPage::from_index(w_param - 0x31);
                    dispatch_action(&rc_handle, hwnd, SettingsAction::SelectPage(next));
                }
                VK_PRIOR | VK_NEXT | VK_UP | VK_DOWN => {
                    let (cw, ch) = client_dimensions(hwnd);
                    let mut changed = false;
                    if let Ok(mut inner) = rc_handle.try_borrow_mut() {
                        let delta = match w_param {
                            VK_PRIOR => -scale_px(180, inner.dpi),
                            VK_NEXT => scale_px(180, inner.dpi),
                            VK_UP => -scale_px(40, inner.dpi),
                            _ => scale_px(40, inner.dpi),
                        };
                        let max_s = inner.layout_for_size(cw, ch).max_scroll_y;
                        let clamped = (inner.scroll_y + delta).clamp(0, max_s);
                        if clamped != inner.scroll_y {
                            inner.scroll_y = clamped;
                            changed = true;
                        }
                    }
                    if changed {
                        unsafe {
                            let _ = InvalidateRect(hwnd, ptr::null(), 0);
                        }
                    }
                }
                _ => {}
            }
            0
        }
        WM_TIMER => {
            if w_param == TIMER_ID_LIVE_REFRESH {
                unsafe {
                    let _ = InvalidateRect(hwnd, ptr::null(), 0);
                }
            } else if w_param == TIMER_ID_BANNER_DISMISS {
                dispatch_action(&rc_handle, hwnd, SettingsAction::DismissBanner);
            }
            0
        }
        WM_CLOSE => {
            // Closing the Settings window keeps halfcutd running silently in the System Tray!
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            unsafe {
                let _ = KillTimer(hwnd, TIMER_ID_LIVE_REFRESH);
                let _ = KillTimer(hwnd, TIMER_ID_BANNER_DISMISS);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            if let Ok(mut inner) = rc_handle.try_borrow_mut() {
                inner.hwnd = ptr::null_mut();
                inner.hovered_action = None;
                inner.pressed_action = None;
                inner.tracking_mouse_leave = false;
                inner.fonts = None;
            }
            unsafe {
                drop(Box::from_raw(raw_ptr));
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) },
    }
}
