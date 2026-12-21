#![allow(clippy::upper_case_acronyms)]

//! Zero-dependency Win32 System Tray (`Shell_NotifyIconW`) controller for `halfcutd.exe`.
//!
//! Runs a hidden top-level `WS_POPUP | WS_EX_TOOLWINDOW` message window so `halfcutd.exe` runs
//! silently without any console or taskbar entry while still receiving `TaskbarCreated`
//! (automatic icon recovery on `explorer.exe` restart) and `WM_ENDSESSION` (graceful ZBT flush
//! on Windows logoff/shutdown).

use std::ffi::c_void;
use std::ptr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use halfcut_ipc::{ForcedInputMode, IpcRequest};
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
const STD_ERROR_HANDLE: DWORD = 0xFFFF_FFF4; // (DWORD)-12
const INVALID_HANDLE_VALUE_ISIZE: isize = -1;

const WS_POPUP: DWORD = 0x8000_0000;
const WS_EX_TOOLWINDOW: DWORD = 0x0000_0080;

const WM_NULL: UINT = 0x0000;
const WM_DESTROY: UINT = 0x0002;
const WM_CLOSE: UINT = 0x0010;
const WM_QUERYENDSESSION: UINT = 0x0011;
const WM_ENDSESSION: UINT = 0x0016;
const WM_CONTEXTMENU: UINT = 0x007B;
const WM_TIMER: UINT = 0x0113;
const WM_LBUTTONUP: UINT = 0x0202;
const WM_RBUTTONUP: UINT = 0x0205;
const WM_APP: UINT = 0x8000;
const WM_TRAY_CALLBACK: UINT = WM_APP + 0x19;
const WM_TRAY_WAKE_SHUTDOWN: UINT = WM_APP + 0x1A;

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
const NIF_INFO: UINT = 0x0000_0010;

const NIIF_INFO: DWORD = 0x0000_0001;
const NIIF_WARNING: DWORD = 0x0000_0002;
const NIIF_NOSOUND: DWORD = 0x0000_0010;

const MF_STRING: UINT = 0x0000_0000;
const MF_GRAYED: UINT = 0x0000_0001;
const MF_DISABLED: UINT = 0x0000_0002;
const MF_CHECKED: UINT = 0x0000_0008;
const MF_SEPARATOR: UINT = 0x0000_0800;

const TPM_RIGHTBUTTON: UINT = 0x0002;
const TPM_BOTTOMALIGN: UINT = 0x0020;
const TPM_NONOTIFY: UINT = 0x0080;
const TPM_RETURNCMD: UINT = 0x0100;

const TRAY_ICON_UID: UINT = 1;
const TIMER_ID_SHUTDOWN_POLL: usize = 1;
const SHUTDOWN_POLL_INTERVAL_MS: UINT = 150;

const IDM_RELOAD_MODEL: i32 = 1001;
const IDM_SAVE_DELTA: i32 = 1002;
const IDM_RESET_SESSION: i32 = 1003;
const IDM_TOGGLE_LIVE_CONV: i32 = 1004;
const IDM_TOGGLE_AUTO_JPEN: i32 = 1005;
const IDM_MODE_AUTO: i32 = 1010;
const IDM_MODE_HIRAGANA: i32 = 1011;
const IDM_MODE_KATAKANA: i32 = 1012;
const IDM_MODE_HALF_KATAKANA: i32 = 1013;
const IDM_EXIT: i32 = 1009;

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
    fn LoadLibraryW(lp_lib_file_name: *const u16) -> HMODULE;
    fn GetProcAddress(h_module: HMODULE, lp_proc_name: *const u8) -> *const c_void;
    fn GetStdHandle(n_std_handle: DWORD) -> HANDLE;
    fn AttachConsole(dw_process_id: DWORD) -> BOOL;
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
    fn CreatePopupMenu() -> HMENU;
    fn AppendMenuW(
        h_menu: HMENU,
        u_flags: UINT,
        u_id_new_item: usize,
        lp_new_item: *const u16,
    ) -> BOOL;
    fn DestroyMenu(h_menu: HMENU) -> BOOL;
    fn GetCursorPos(lp_point: *mut POINT) -> BOOL;
    fn SetForegroundWindow(h_wnd: HWND) -> BOOL;
    fn TrackPopupMenu(
        h_menu: HMENU,
        u_flags: UINT,
        x: i32,
        y: i32,
        n_reserved: i32,
        h_wnd: HWND,
        prc_rect: *const c_void,
    ) -> BOOL;
    fn GetSystemMetrics(n_index: i32) -> i32;
    fn CreateIconIndirect(piconinfo: *const ICONINFO) -> HICON;
    fn DestroyIcon(h_icon: HICON) -> BOOL;
    fn LoadIconW(h_instance: HINSTANCE, lp_icon_name: *const u16) -> HICON;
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

fn to_wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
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
}

impl TrayWindowState {
    fn base_nid(&self) -> NOTIFYICONDATAW {
        let tip = self.current_tooltip();
        NOTIFYICONDATAW {
            cb_size: std::mem::size_of::<NOTIFYICONDATAW>() as DWORD,
            h_wnd: self.hwnd,
            u_id: TRAY_ICON_UID,
            u_flags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            u_callback_message: WM_TRAY_CALLBACK,
            h_icon: self.hicon,
            sz_tip: encode_utf16_fixed(&tip),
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
        let nid = self.base_nid();
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
        if ok != 0 {
            self.icon_added = true;
        } else {
            let mod_ok = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
            if mod_ok != 0 {
                self.icon_added = true;
            }
        }
    }

    fn refresh_tooltip(&self) {
        if !self.icon_added || self.hwnd.is_null() {
            return;
        }
        let nid = self.base_nid();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn show_balloon(&self, title: &str, body: &str, warning: bool) {
        if !self.icon_added || self.hwnd.is_null() {
            return;
        }
        let mut nid = self.base_nid();
        nid.u_flags |= NIF_INFO;
        nid.sz_info_title = encode_utf16_fixed(title);
        nid.sz_info = encode_utf16_fixed(body);
        nid.dw_info_flags = if warning {
            NIIF_WARNING | NIIF_NOSOUND
        } else {
            NIIF_INFO | NIIF_NOSOUND
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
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

    fn show_context_menu(&mut self) {
        self.refresh_tooltip();
        let summary = match self.daemon.core.lock() {
            Ok(guard) => guard.tray_summary(&self.daemon.bound_endpoint),
            Err(poisoned) => poisoned
                .into_inner()
                .tray_summary(&self.daemon.bound_endpoint),
        };

        let hmenu = unsafe { CreatePopupMenu() };
        if hmenu.is_null() {
            return;
        }

        let title_line = to_wide_z(&format!("Halfcut Japanese IME v{}", summary.version));
        let model_line = to_wide_z(&summary.menu_model_line());
        let endpoint_line = to_wide_z(&format!("待機: {}", summary.endpoint));
        let shortcut_line = to_wide_z("操作: F6〜F10 強制かな/カナ/英数 · Ctrl×2 訂正学習");
        let mode_auto_line = to_wide_z("入力モード: 自動変換 (漢字・日英) (&A)");
        let mode_hira_line = to_wide_z("入力モード: 強制ひらがな固定 (&H)");
        let mode_kata_line = to_wide_z("入力モード: 強制カタカナ固定 (&K)");
        let mode_hkata_line = to_wide_z("入力モード: 強制半角ｶﾀｶﾅ固定 (&W)");
        let live_conv_line = to_wide_z("ライブ漢字変換 (自動漢字変換) (&L)");
        let auto_jpen_line = to_wide_z("自動日英認識 (モードレス英語) (&E)");
        let reload_line = to_wide_z("モデル・辞書を再読み込み (&R)");
        let save_line = to_wide_z("ZBT 学習データを保存 (&S)");
        let reset_line = to_wide_z("変換セッション文脈をリセット (&C)");
        let exit_line = to_wide_z("Halfcut デーモンを終了 (&X)");

        let live_flags = MF_STRING
            | if summary.live_conversion {
                MF_CHECKED
            } else {
                0
            };
        let jpen_flags = MF_STRING | if summary.auto_jpen { MF_CHECKED } else { 0 };
        let mode_flag = |m: ForcedInputMode| -> UINT {
            MF_STRING
                | if summary.forced_input_mode == m {
                    MF_CHECKED
                } else {
                    0
                }
        };

        unsafe {
            let _ = AppendMenuW(
                hmenu,
                MF_STRING | MF_GRAYED | MF_DISABLED,
                0,
                title_line.as_ptr(),
            );
            let _ = AppendMenuW(
                hmenu,
                MF_STRING | MF_GRAYED | MF_DISABLED,
                0,
                model_line.as_ptr(),
            );
            let _ = AppendMenuW(
                hmenu,
                MF_STRING | MF_GRAYED | MF_DISABLED,
                0,
                endpoint_line.as_ptr(),
            );
            let _ = AppendMenuW(
                hmenu,
                MF_STRING | MF_GRAYED | MF_DISABLED,
                0,
                shortcut_line.as_ptr(),
            );
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, ptr::null());
            let _ = AppendMenuW(
                hmenu,
                mode_flag(ForcedInputMode::Auto),
                IDM_MODE_AUTO as usize,
                mode_auto_line.as_ptr(),
            );
            let _ = AppendMenuW(
                hmenu,
                mode_flag(ForcedInputMode::Hiragana),
                IDM_MODE_HIRAGANA as usize,
                mode_hira_line.as_ptr(),
            );
            let _ = AppendMenuW(
                hmenu,
                mode_flag(ForcedInputMode::Katakana),
                IDM_MODE_KATAKANA as usize,
                mode_kata_line.as_ptr(),
            );
            let _ = AppendMenuW(
                hmenu,
                mode_flag(ForcedInputMode::HalfKatakana),
                IDM_MODE_HALF_KATAKANA as usize,
                mode_hkata_line.as_ptr(),
            );
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, ptr::null());
            let _ = AppendMenuW(
                hmenu,
                live_flags,
                IDM_TOGGLE_LIVE_CONV as usize,
                live_conv_line.as_ptr(),
            );
            let _ = AppendMenuW(
                hmenu,
                jpen_flags,
                IDM_TOGGLE_AUTO_JPEN as usize,
                auto_jpen_line.as_ptr(),
            );
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, ptr::null());
            let _ = AppendMenuW(
                hmenu,
                MF_STRING,
                IDM_RELOAD_MODEL as usize,
                reload_line.as_ptr(),
            );
            let _ = AppendMenuW(
                hmenu,
                MF_STRING,
                IDM_SAVE_DELTA as usize,
                save_line.as_ptr(),
            );
            let _ = AppendMenuW(
                hmenu,
                MF_STRING,
                IDM_RESET_SESSION as usize,
                reset_line.as_ptr(),
            );
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, ptr::null());
            let _ = AppendMenuW(hmenu, MF_STRING, IDM_EXIT as usize, exit_line.as_ptr());
        }

        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
        }
        let selected_cmd = unsafe {
            TrackPopupMenu(
                hmenu,
                TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_NONOTIFY | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                ptr::null(),
            )
        };
        unsafe {
            let _ = PostMessageW(self.hwnd, WM_NULL, 0, 0);
            let _ = DestroyMenu(hmenu);
        }

        match selected_cmd {
            IDM_MODE_AUTO => {
                if let Ok(mut guard) = self.daemon.core.lock() {
                    guard.set_forced_input_mode(ForcedInputMode::Auto);
                }
                self.refresh_tooltip();
            }
            IDM_MODE_HIRAGANA => {
                if let Ok(mut guard) = self.daemon.core.lock() {
                    guard.set_forced_input_mode(ForcedInputMode::Hiragana);
                }
                self.refresh_tooltip();
            }
            IDM_MODE_KATAKANA => {
                if let Ok(mut guard) = self.daemon.core.lock() {
                    guard.set_forced_input_mode(ForcedInputMode::Katakana);
                }
                self.refresh_tooltip();
            }
            IDM_MODE_HALF_KATAKANA => {
                if let Ok(mut guard) = self.daemon.core.lock() {
                    guard.set_forced_input_mode(ForcedInputMode::HalfKatakana);
                }
                self.refresh_tooltip();
            }
            IDM_TOGGLE_LIVE_CONV => {
                if let Ok(mut guard) = self.daemon.core.lock() {
                    let next = !guard.is_live_conversion();
                    guard.set_live_conversion(next);
                }
                self.refresh_tooltip();
            }
            IDM_TOGGLE_AUTO_JPEN => {
                if let Ok(mut guard) = self.daemon.core.lock() {
                    let next = !guard.is_auto_jpen();
                    guard.set_auto_jpen(next);
                }
                self.refresh_tooltip();
            }
            IDM_RELOAD_MODEL => {
                let res = match self.daemon.core.lock() {
                    Ok(mut guard) => guard.reload_default_or_current(),
                    Err(poisoned) => poisoned.into_inner().reload_default_or_current(),
                };
                self.refresh_tooltip();
                match res {
                    Ok(preset) => {
                        self.show_balloon(
                            "Halfcut Japanese IME",
                            &format!("モデル・辞書を再読み込みしました ({preset})"),
                            false,
                        );
                    }
                    Err(err) => {
                        self.show_balloon("Halfcut モデル再読み込み失敗", &err, true);
                    }
                }
            }
            IDM_SAVE_DELTA => {
                let res = match self.daemon.core.lock() {
                    Ok(guard) => guard.flush_user_delta(),
                    Err(poisoned) => poisoned.into_inner().flush_user_delta(),
                };
                match res {
                    Ok(saved_path) => {
                        self.show_balloon(
                            "Halfcut Japanese IME",
                            &format!("ZBT 学習データを保存しました: {}", saved_path.display()),
                            false,
                        );
                    }
                    Err(err) => {
                        self.show_balloon("Halfcut ZBT 保存失敗", &err, true);
                    }
                }
            }
            IDM_RESET_SESSION => {
                if let Ok(mut guard) = self.daemon.core.lock() {
                    let _ = guard.handle_request(IpcRequest::ResetSession);
                }
                self.refresh_tooltip();
            }
            IDM_EXIT => {
                self.daemon.request_shutdown_and_save();
                self.remove_tray_icon();
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
            _ => {}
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
                if event == WM_RBUTTONUP || event == WM_CONTEXTMENU || event == WM_LBUTTONUP {
                    state.show_context_menu();
                }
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
                if w_param == TIMER_ID_SHUTDOWN_POLL
                    && state.daemon.shutdown.load(Ordering::Acquire)
                {
                    state.remove_tray_icon();
                    unsafe {
                        let _ = DestroyWindow(hwnd);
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

fn enable_win11_dark_tray_theme(hwnd: HWND) {
    type SetPreferredAppModeFn = unsafe extern "system" fn(i32) -> i32;
    type FlushMenuThemesFn = unsafe extern "system" fn();
    type DwmSetWindowAttributeFn =
        unsafe extern "system" fn(HWND, DWORD, *const c_void, DWORD) -> i32;

    unsafe {
        let uxtheme = to_wide_z("uxtheme.dll");
        let h_ux = LoadLibraryW(uxtheme.as_ptr());
        if !h_ux.is_null() {
            // Ordinal 135: SetPreferredAppMode(AllowDark = 1) on Win10 1903+ / Win11
            // (and AllowDarkModeForApp(TRUE = 1) on Win10 1809).
            let raw_135 = GetProcAddress(h_ux, 135usize as *const u8);
            if !raw_135.is_null() {
                let set_mode: SetPreferredAppModeFn = std::mem::transmute(raw_135);
                let _ = set_mode(1);
            }
            let raw_136 = GetProcAddress(h_ux, 136usize as *const u8);
            if !raw_136.is_null() {
                let flush_themes: FlushMenuThemesFn = std::mem::transmute(raw_136);
                flush_themes();
            }
        }
        if !hwnd.is_null() {
            let dwmapi = to_wide_z("dwmapi.dll");
            let h_dwm = LoadLibraryW(dwmapi.as_ptr());
            if !h_dwm.is_null() {
                let raw_dwm = GetProcAddress(h_dwm, c"DwmSetWindowAttribute".as_ptr().cast());
                if !raw_dwm.is_null() {
                    let dwm_set: DwmSetWindowAttributeFn = std::mem::transmute(raw_dwm);
                    let dark: BOOL = 1;
                    let _ = dwm_set(
                        hwnd,
                        20, // DWMWA_USE_IMMERSIVE_DARK_MODE
                        (&dark as *const BOOL) as *const c_void,
                        std::mem::size_of::<BOOL>() as DWORD,
                    );
                }
            }
        }
    }
}

/// Runs `halfcutd` silently in the Windows System Tray until exited from the tray menu,
/// stopped via `halfcut daemon-stop` IPC, or logged off by Windows.
pub fn run_with_system_tray(mut daemon: RunningDaemon) -> Result<(), String> {
    enable_win11_dark_tray_theme(ptr::null_mut());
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
    enable_win11_dark_tray_theme(hwnd);

    let taskbar_created_name = to_wide_z("TaskbarCreated");
    let taskbar_created_msg = unsafe { RegisterWindowMessageW(taskbar_created_name.as_ptr()) };

    // Allow explorer.exe (Medium Integrity) to deliver tray mouse callbacks and TaskbarCreated
    // notifications even if halfcutd.exe was launched from an elevated installer prompt (UIPI).
    unsafe {
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_TRAY_CALLBACK, MSGFLT_ALLOW, ptr::null_mut());
        let _ =
            ChangeWindowMessageFilterEx(hwnd, WM_TRAY_WAKE_SHUTDOWN, MSGFLT_ALLOW, ptr::null_mut());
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
    state.daemon.shutdown.store(true, Ordering::Release);
    state.daemon.join_in_place();
    drop(state);
    Ok(())
}
