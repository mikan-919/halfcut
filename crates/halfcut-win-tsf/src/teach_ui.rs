//! Double-`Ctrl` inline correction & user-feedback popup (`TeachPopupLayout`,
//! `CtrlDoubleTapDetector`, and zero-dependency Win32 dark-mode floating `EDIT` box).

use std::time::{Duration, Instant};

use crate::candidate_ui::{CandidatePopupLayout, ScreenRect};
use crate::key_mapper::{KeyModifiers, is_ctrl_vk};

/// Maximum press-to-release duration for a single clean `Ctrl` tap.
pub const CTRL_TAP_MAX_HOLD: Duration = Duration::from_millis(350);
/// Maximum release-to-second-press gap for a `Ctrl` double-tap.
pub const CTRL_DOUBLE_TAP_MAX_GAP: Duration = Duration::from_millis(380);
/// Grace window keeping an armed second-tap alive between `OnTestKeyDown` and `OnKeyDown`.
const CTRL_ARMED_GRACE: Duration = Duration::from_millis(150);

pub const TEACH_POPUP_WIDTH_PX: i32 = 340;
pub const TEACH_POPUP_HEIGHT_PX: i32 = 88;
pub const TEACH_POPUP_SIDE_GAP_PX: i32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CtrlTapPhase {
    Idle,
    FirstDown { down_at: Instant },
    WaitingSecondDown { first_up_at: Instant },
    SecondDownArmed { armed_at: Instant },
}

/// Pure, deterministic state machine detecting bare `Ctrl` double-taps while actively composing.
///
/// - Never triggers when `!composing` (so idle double-`Ctrl` shortcuts in IDEs / PowerToys work untouched).
/// - Immediately cancels if any non-`Ctrl` key is pressed (`Ctrl+J`, `Ctrl+C`, etc.) or if `Shift`/`Alt` is held.
/// - Ignores key auto-repeats while `Ctrl` is held down.
#[derive(Debug, Clone)]
pub struct CtrlDoubleTapDetector {
    phase: CtrlTapPhase,
}

impl Default for CtrlDoubleTapDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl CtrlDoubleTapDetector {
    pub const fn new() -> Self {
        Self {
            phase: CtrlTapPhase::Idle,
        }
    }

    pub fn reset(&mut self) {
        self.phase = CtrlTapPhase::Idle;
    }

    /// Evaluates `ITfKeyEventSink::OnTestKeyDown`.
    ///
    /// Returns `true` ONLY on the second `Ctrl` press of a valid double-tap while `composing && !teach_open`,
    /// instructing MSCTF to invoke `OnKeyDown(VK_CONTROL)` where the popup is opened.
    pub fn on_test_key_down(
        &mut self,
        vk: u16,
        is_repeat: bool,
        mods: KeyModifiers,
        composing: bool,
        teach_open: bool,
        now: Instant,
    ) -> bool {
        if !composing || teach_open || mods.shift || mods.alt {
            self.phase = CtrlTapPhase::Idle;
            return false;
        }
        if !is_ctrl_vk(vk) {
            self.phase = CtrlTapPhase::Idle;
            return false;
        }

        match self.phase {
            CtrlTapPhase::Idle => {
                if !is_repeat {
                    self.phase = CtrlTapPhase::FirstDown { down_at: now };
                }
                false
            }
            CtrlTapPhase::FirstDown { down_at } => {
                if now.saturating_duration_since(down_at) > CTRL_TAP_MAX_HOLD {
                    self.phase = CtrlTapPhase::Idle;
                }
                false
            }
            CtrlTapPhase::WaitingSecondDown { first_up_at } => {
                if !is_repeat
                    && now.saturating_duration_since(first_up_at) <= CTRL_DOUBLE_TAP_MAX_GAP
                {
                    self.phase = CtrlTapPhase::SecondDownArmed { armed_at: now };
                    true
                } else {
                    self.phase = if is_repeat {
                        CtrlTapPhase::Idle
                    } else {
                        CtrlTapPhase::FirstDown { down_at: now }
                    };
                    false
                }
            }
            CtrlTapPhase::SecondDownArmed { armed_at } => {
                if now.saturating_duration_since(armed_at) <= CTRL_ARMED_GRACE {
                    true
                } else {
                    self.phase = CtrlTapPhase::Idle;
                    false
                }
            }
        }
    }

    /// Evaluates `ITfKeyEventSink::OnTestKeyUp`.
    pub fn on_test_key_up(&mut self, vk: u16, composing: bool, teach_open: bool, now: Instant) {
        if !composing || teach_open || !is_ctrl_vk(vk) {
            if !matches!(self.phase, CtrlTapPhase::SecondDownArmed { .. }) {
                self.phase = CtrlTapPhase::Idle;
            }
            return;
        }
        if let CtrlTapPhase::FirstDown { down_at } = self.phase {
            if now.saturating_duration_since(down_at) <= CTRL_TAP_MAX_HOLD {
                self.phase = CtrlTapPhase::WaitingSecondDown { first_up_at: now };
            } else {
                self.phase = CtrlTapPhase::Idle;
            }
        }
    }

    /// Consumes an armed double-tap inside `ITfKeyEventSink::OnKeyDown`.
    pub fn consume_armed_on_key_down(&mut self, vk: u16, now: Instant) -> bool {
        if is_ctrl_vk(vk)
            && let CtrlTapPhase::SecondDownArmed { armed_at } = self.phase
        {
            self.phase = CtrlTapPhase::Idle;
            return now.saturating_duration_since(armed_at) <= CTRL_ARMED_GRACE;
        }
        if !is_ctrl_vk(vk) {
            self.phase = CtrlTapPhase::Idle;
        }
        false
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeachPopupLayout {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub header_text: String,
    pub placed_to_side: bool,
}

impl TeachPopupLayout {
    /// Places the feedback input box directly beside (`caret_rect.right + 10`, or beside an active
    /// candidate popup), flipping to the left or below when constrained by `work_area`.
    pub fn compute(
        caret_rect: ScreenRect,
        candidate_popup: Option<&CandidatePopupLayout>,
        work_area: ScreenRect,
        raw_keys: &str,
    ) -> Self {
        let width = TEACH_POPUP_WIDTH_PX;
        let height = TEACH_POPUP_HEIGHT_PX;
        let trimmed = raw_keys.trim();
        let display_key: String = if trimmed.chars().count() > 28 {
            let prefix: String = trimmed.chars().take(25).collect();
            format!("{prefix}...")
        } else {
            trimmed.to_string()
        };
        let header_text = format!("訂正・学習  [{display_key}]");

        let valid_work = work_area.width() > 0 && work_area.height() > 0;
        let anchor_right = candidate_popup
            .map(|p| p.x + p.width)
            .unwrap_or(caret_rect.right);
        let anchor_left = candidate_popup.map(|p| p.x).unwrap_or(caret_rect.left);
        let anchor_top = candidate_popup
            .map(|p| p.y)
            .unwrap_or(caret_rect.top.saturating_sub(4));

        let mut x = anchor_right + TEACH_POPUP_SIDE_GAP_PX;
        let mut y = anchor_top;
        let mut placed_to_side = true;

        if valid_work {
            if x + width > work_area.right {
                let left_x = anchor_left - width - TEACH_POPUP_SIDE_GAP_PX;
                if left_x >= work_area.left {
                    x = left_x;
                } else {
                    placed_to_side = false;
                    x = (work_area.right - width).max(work_area.left);
                    y = caret_rect.bottom + 6;
                }
            }
            if y + height > work_area.bottom {
                let above_y = caret_rect.top - height - 6;
                if !placed_to_side && above_y >= work_area.top {
                    y = above_y;
                } else {
                    y = (work_area.bottom - height).max(work_area.top);
                }
            }
            if x < work_area.left {
                x = work_area.left;
            }
            if y < work_area.top {
                y = work_area.top;
            }
        }

        Self {
            x,
            y,
            width,
            height,
            header_text,
            placed_to_side,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TeachPopupEvent {
    Submit(String),
    Cancel,
    Dismiss,
}

#[cfg(target_os = "windows")]
pub mod win32_teach {
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::{TeachPopupEvent, TeachPopupLayout};
    use crate::candidate_ui::ScreenRect;
    use crate::key_mapper::{VK_CONTROL, VK_ESCAPE, VK_RETURN};

    type HWND = *mut c_void;
    type HDC = *mut c_void;
    type HBRUSH = *mut c_void;
    type HFONT = *mut c_void;
    type HGDIOBJ = *mut c_void;
    type HINSTANCE = *mut c_void;
    type HICON = *mut c_void;
    type HCURSOR = *mut c_void;
    type ATOM = u16;
    type UINT = u32;
    type DWORD = u32;
    type WORD = u16;
    type BOOL = i32;
    type WPARAM = usize;
    type LPARAM = isize;
    type LRESULT = isize;
    type COLORREF = u32;

    type WndProcFn = unsafe extern "system" fn(HWND, UINT, WPARAM, LPARAM) -> LRESULT;
    pub type TeachEventCallback = unsafe fn(*mut c_void, TeachPopupEvent);

    const WS_POPUP: DWORD = 0x8000_0000;
    const WS_CLIPCHILDREN: DWORD = 0x0200_0000;
    const WS_CHILD: DWORD = 0x4000_0000;
    const WS_VISIBLE: DWORD = 0x1000_0000;
    const ES_LEFT: DWORD = 0x0000;
    const ES_AUTOHSCROLL: DWORD = 0x0080;

    const WS_EX_TOPMOST: DWORD = 0x0000_0008;
    const WS_EX_TOOLWINDOW: DWORD = 0x0000_0080;

    const SW_HIDE: i32 = 0;
    const HWND_TOPMOST: HWND = (-1isize) as HWND;
    const SWP_SHOWWINDOW: UINT = 0x0040;

    const WM_SETFOCUS: UINT = 0x0007;
    const WM_KILLFOCUS: UINT = 0x0008;
    const WM_PAINT: UINT = 0x000F;
    const WM_ERASEBKGND: UINT = 0x0014;
    const WM_SETFONT: UINT = 0x0030;
    const WM_KEYDOWN: UINT = 0x0100;
    const WM_CHAR: UINT = 0x0102;
    const WM_CTLCOLOREDIT: UINT = 0x0133;
    const WM_LBUTTONDOWN: UINT = 0x0201;

    const EM_SETSEL: UINT = 0x00B1;
    const EM_SETMARGINS: UINT = 0x00D3;
    const EC_LEFTMARGIN: WPARAM = 0x0001;
    const EC_RIGHTMARGIN: WPARAM = 0x0002;

    const WM_APP_TEACH_SUBMIT: UINT = 0x8000 + 0x41;
    const WM_APP_TEACH_CANCEL: UINT = 0x8000 + 0x42;
    const WM_APP_TEACH_DISMISS: UINT = 0x8000 + 0x43;

    const TRANSPARENT: i32 = 1;
    const DT_LEFT: UINT = 0x0000;
    const DT_VCENTER: UINT = 0x0004;
    const DT_SINGLELINE: UINT = 0x0020;
    const DT_NOPREFIX: UINT = 0x0800;

    const FW_NORMAL: i32 = 400;
    const FW_SEMIBOLD: i32 = 600;
    const DEFAULT_CHARSET: DWORD = 1;
    const OUT_DEFAULT_PRECIS: DWORD = 0;
    const CLIP_DEFAULT_PRECIS: DWORD = 0;
    const CLEARTYPE_QUALITY: DWORD = 5;
    const DEFAULT_PITCH: DWORD = 0;

    const GWLP_WNDPROC: i32 = -4;
    const GWLP_USERDATA: i32 = -21;

    const INPUT_KEYBOARD: DWORD = 1;
    const KEYEVENTF_KEYUP: DWORD = 0x0002;
    const KEYEVENTF_UNICODE: DWORD = 0x0004;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct RECT {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct POINT {
        x: i32,
        y: i32,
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
    struct WNDCLASSEXW {
        cb_size: UINT,
        style: UINT,
        lpfn_wnd_proc: WndProcFn,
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
    #[derive(Clone, Copy)]
    struct GUITHREADINFO {
        cb_size: DWORD,
        flags: DWORD,
        hwnd_active: HWND,
        hwnd_focus: HWND,
        hwnd_capture: HWND,
        hwnd_menu_owner: HWND,
        hwnd_move_size: HWND,
        hwnd_caret: HWND,
        rc_caret: RECT,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KEYBDINPUT {
        w_vk: WORD,
        w_scan: WORD,
        dw_flags: DWORD,
        time: DWORD,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    union INPUTUNION {
        ki: KEYBDINPUT,
        _pad: [u8; 32],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct INPUT {
        r#type: DWORD,
        u: INPUTUNION,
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
        fn ShowWindow(h_wnd: HWND, n_cmd_show: i32) -> BOOL;
        fn SetWindowPos(
            h_wnd: HWND,
            h_wnd_insert_after: HWND,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            u_flags: UINT,
        ) -> BOOL;
        fn InvalidateRect(h_wnd: HWND, lp_rect: *const RECT, b_erase: BOOL) -> BOOL;
        fn BeginPaint(h_wnd: HWND, lp_paint: *mut PAINTSTRUCT) -> HDC;
        fn EndPaint(h_wnd: HWND, lp_paint: *const PAINTSTRUCT) -> BOOL;
        fn FillRect(h_dc: HDC, lprc: *const RECT, hbr: HBRUSH) -> i32;
        fn FrameRect(h_dc: HDC, lprc: *const RECT, hbr: HBRUSH) -> i32;
        fn DrawTextW(
            hdc: HDC,
            lpch_text: *const u16,
            cch_text: i32,
            lprc: *mut RECT,
            format: UINT,
        ) -> i32;
        fn DefWindowProcW(h_wnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> LRESULT;
        fn CallWindowProcW(
            lp_prev_wnd_func: WndProcFn,
            h_wnd: HWND,
            msg: UINT,
            w_param: WPARAM,
            l_param: LPARAM,
        ) -> LRESULT;
        fn SetWindowLongPtrW(h_wnd: HWND, n_index: i32, dw_new_long: isize) -> isize;
        fn GetWindowLongPtrW(h_wnd: HWND, n_index: i32) -> isize;
        fn SendMessageW(h_wnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> LRESULT;
        fn PostMessageW(h_wnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> BOOL;
        fn SetWindowTextW(h_wnd: HWND, lp_string: *const u16) -> BOOL;
        fn GetWindowTextLengthW(h_wnd: HWND) -> i32;
        fn GetWindowTextW(h_wnd: HWND, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn SetFocus(h_wnd: HWND) -> HWND;
        fn GetFocus() -> HWND;
        fn GetForegroundWindow() -> HWND;
        fn SetForegroundWindow(h_wnd: HWND) -> BOOL;
        fn GetKeyState(n_virt_key: i32) -> i16;
        fn GetGUIThreadInfo(id_thread: DWORD, pgui: *mut GUITHREADINFO) -> BOOL;
        fn ClientToScreen(h_wnd: HWND, lp_point: *mut POINT) -> BOOL;
        fn GetWindowRect(h_wnd: HWND, lp_rect: *mut RECT) -> BOOL;
        fn SendInput(c_inputs: UINT, p_inputs: *const INPUT, cb_size: i32) -> UINT;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateSolidBrush(color: COLORREF) -> HBRUSH;
        fn DeleteObject(ho: HGDIOBJ) -> BOOL;
        fn SelectObject(hdc: HDC, h: HGDIOBJ) -> HGDIOBJ;
        fn SetBkMode(hdc: HDC, mode: i32) -> i32;
        fn SetBkColor(hdc: HDC, color: COLORREF) -> COLORREF;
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
    }

    const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
        (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
    }

    fn to_wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    static TEACH_CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

    fn teach_class_name_wide() -> &'static [u16] {
        static NAME: OnceLock<Vec<u16>> = OnceLock::new();
        NAME.get_or_init(|| {
            to_wide_z(concat!(
                "HalfcutTeachPopupWindow_",
                env!("CARGO_PKG_VERSION")
            ))
        })
    }

    fn edit_class_name_wide() -> &'static [u16] {
        static EDIT: OnceLock<Vec<u16>> = OnceLock::new();
        EDIT.get_or_init(|| to_wide_z("EDIT"))
    }

    fn create_ui_font(height: i32, weight: i32) -> HFONT {
        let face = to_wide_z("Yu Gothic UI");
        unsafe {
            CreateFontW(
                height,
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
                face.as_ptr(),
            )
        }
    }

    struct TeachPopupWinState {
        popup_hwnd: HWND,
        edit_hwnd: HWND,
        orig_edit_proc: isize,
        edit_bg_brush: HBRUSH,
        edit_font: HFONT,
        header_text: String,
        width: i32,
        height: i32,
        closing: bool,
        on_event: Option<TeachEventCallback>,
        cb_ctx: *mut c_void,
    }

    fn ensure_teach_class_registered(hinst: HINSTANCE) {
        if TEACH_CLASS_REGISTERED.load(Ordering::Acquire) {
            return;
        }
        let wc = WNDCLASSEXW {
            cb_size: std::mem::size_of::<WNDCLASSEXW>() as UINT,
            style: 0,
            lpfn_wnd_proc: teach_wnd_proc,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: ptr::null_mut(),
            h_cursor: ptr::null_mut(),
            hbr_background: ptr::null_mut(),
            lpsz_menu_name: ptr::null(),
            lpsz_class_name: teach_class_name_wide().as_ptr(),
            h_icon_sm: ptr::null_mut(),
        };
        let atom = unsafe { RegisterClassExW(&wc) };
        if atom != 0 {
            TEACH_CLASS_REGISTERED.store(true, Ordering::Release);
        }
    }

    fn read_edit_text(edit_hwnd: HWND) -> String {
        if edit_hwnd.is_null() {
            return String::new();
        }
        let len = unsafe { GetWindowTextLengthW(edit_hwnd) };
        if len <= 0 {
            return String::new();
        }
        let cap = (len as usize).saturating_add(1);
        let mut buf = vec![0u16; cap];
        let copied = unsafe { GetWindowTextW(edit_hwnd, buf.as_mut_ptr(), cap as i32) };
        if copied <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..copied as usize])
            .chars()
            .filter(|&c| c != '\r' && c != '\n' && c != '\0')
            .collect()
    }

    unsafe extern "system" fn edit_subclass_proc(
        hwnd: HWND,
        msg: UINT,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let state_ptr =
            unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut TeachPopupWinState;
        if state_ptr.is_null() {
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        let state = unsafe { &mut *state_ptr };
        if state.orig_edit_proc == 0 {
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        let orig: WndProcFn = unsafe { std::mem::transmute(state.orig_edit_proc) };

        match msg {
            WM_KEYDOWN => {
                let vk = (wparam & 0xFFFF) as u16;
                if vk == VK_RETURN {
                    unsafe {
                        let _ = PostMessageW(state.popup_hwnd, WM_APP_TEACH_SUBMIT, 0, 0);
                    }
                    return 0;
                }
                if vk == VK_ESCAPE {
                    unsafe {
                        let _ = PostMessageW(state.popup_hwnd, WM_APP_TEACH_CANCEL, 0, 0);
                    }
                    return 0;
                }
                if vk == b'A' as u16 && unsafe { GetKeyState(VK_CONTROL as i32) } < 0 {
                    unsafe {
                        let _ = SendMessageW(hwnd, EM_SETSEL, 0, -1);
                    }
                    return 0;
                }
            }
            WM_CHAR => {
                if wparam == 0x0D || wparam == 0x1B || wparam == 0x01 {
                    return 0;
                }
            }
            WM_KILLFOCUS => {
                let res = unsafe { CallWindowProcW(orig, hwnd, msg, wparam, lparam) };
                if !state.closing {
                    let next_hwnd = wparam as HWND;
                    if next_hwnd != state.popup_hwnd && next_hwnd != hwnd {
                        unsafe {
                            let _ = PostMessageW(state.popup_hwnd, WM_APP_TEACH_DISMISS, 0, 0);
                        }
                    }
                }
                return res;
            }
            _ => {}
        }

        unsafe { CallWindowProcW(orig, hwnd, msg, wparam, lparam) }
    }

    unsafe extern "system" fn teach_wnd_proc(
        hwnd: HWND,
        msg: UINT,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let state_ptr =
            unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut TeachPopupWinState;

        match msg {
            WM_ERASEBKGND => 1,
            WM_SETFOCUS | WM_LBUTTONDOWN => {
                if !state_ptr.is_null() {
                    let st = unsafe { &*state_ptr };
                    if !st.closing && !st.edit_hwnd.is_null() {
                        unsafe {
                            let _ = SetFocus(st.edit_hwnd);
                        }
                    }
                }
                0
            }
            WM_CTLCOLOREDIT => {
                if !state_ptr.is_null() {
                    let st = unsafe { &*state_ptr };
                    let hdc = wparam as HDC;
                    unsafe {
                        SetTextColor(hdc, rgb(0xF8, 0xFA, 0xFC));
                        SetBkColor(hdc, rgb(0x0F, 0x13, 0x1A));
                    }
                    return st.edit_bg_brush as LRESULT;
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT {
                    hdc: ptr::null_mut(),
                    f_erase: 0,
                    rc_paint: RECT::default(),
                    f_restore: 0,
                    f_inc_update: 0,
                    rgb_reserved: [0u8; 32],
                };
                let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
                if !hdc.is_null() && !state_ptr.is_null() {
                    paint_teach_card(hdc, unsafe { &*state_ptr });
                }
                unsafe {
                    EndPaint(hwnd, &ps);
                }
                0
            }
            WM_APP_TEACH_SUBMIT => {
                if !state_ptr.is_null() {
                    let st = unsafe { &mut *state_ptr };
                    if !st.closing {
                        st.closing = true;
                        let text = read_edit_text(st.edit_hwnd);
                        unsafe {
                            ShowWindow(hwnd, SW_HIDE);
                        }
                        if let Some(cb) = st.on_event {
                            let ev = if text.is_empty() {
                                TeachPopupEvent::Cancel
                            } else {
                                TeachPopupEvent::Submit(text)
                            };
                            unsafe {
                                cb(st.cb_ctx, ev);
                            }
                        }
                    }
                }
                0
            }
            WM_APP_TEACH_CANCEL => {
                if !state_ptr.is_null() {
                    let st = unsafe { &mut *state_ptr };
                    if !st.closing {
                        st.closing = true;
                        unsafe {
                            ShowWindow(hwnd, SW_HIDE);
                        }
                        if let Some(cb) = st.on_event {
                            unsafe {
                                cb(st.cb_ctx, TeachPopupEvent::Cancel);
                            }
                        }
                    }
                }
                0
            }
            WM_APP_TEACH_DISMISS => {
                if !state_ptr.is_null() {
                    let st = unsafe { &mut *state_ptr };
                    if !st.closing {
                        st.closing = true;
                        unsafe {
                            ShowWindow(hwnd, SW_HIDE);
                        }
                        if let Some(cb) = st.on_event {
                            unsafe {
                                cb(st.cb_ctx, TeachPopupEvent::Dismiss);
                            }
                        }
                    }
                }
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn paint_teach_card(hdc: HDC, state: &TeachPopupWinState) {
        let full_rc = RECT {
            left: 0,
            top: 0,
            right: state.width,
            bottom: state.height,
        };
        let field_border_rc = RECT {
            left: 11,
            top: 28,
            right: state.width - 11,
            bottom: 58,
        };
        let field_inner_rc = RECT {
            left: 12,
            top: 29,
            right: state.width - 12,
            bottom: 57,
        };

        let bg_brush = unsafe { CreateSolidBrush(rgb(0x18, 0x1C, 0x24)) };
        let outer_border_brush = unsafe { CreateSolidBrush(rgb(0x38, 0xBD, 0xF8)) };
        let inner_border_brush = unsafe { CreateSolidBrush(rgb(0x33, 0x41, 0x55)) };

        unsafe {
            FillRect(hdc, &full_rc, bg_brush);
            FrameRect(hdc, &full_rc, outer_border_brush);
            FillRect(hdc, &field_inner_rc, state.edit_bg_brush);
            FrameRect(hdc, &field_border_rc, inner_border_brush);
            SetBkMode(hdc, TRANSPARENT);
        }

        let header_font = create_ui_font(-13, FW_SEMIBOLD);
        let old_font = if !header_font.is_null() {
            unsafe { SelectObject(hdc, header_font as HGDIOBJ) }
        } else {
            ptr::null_mut()
        };

        let mut header_rc = RECT {
            left: 12,
            top: 5,
            right: state.width - 12,
            bottom: 26,
        };
        let header_wide: Vec<u16> = state.header_text.encode_utf16().collect();
        unsafe {
            SetTextColor(hdc, rgb(0x7D, 0xD3, 0xFC));
            DrawTextW(
                hdc,
                header_wide.as_ptr(),
                header_wide.len() as i32,
                &mut header_rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }

        let hint_font = create_ui_font(-12, FW_NORMAL);
        if !hint_font.is_null() {
            unsafe {
                SelectObject(hdc, hint_font as HGDIOBJ);
            }
        }
        let hint_str = "Enter: 学習して入力   Esc: 戻る";
        let hint_wide: Vec<u16> = hint_str.encode_utf16().collect();
        let mut hint_rc = RECT {
            left: 12,
            top: 61,
            right: state.width - 12,
            bottom: state.height - 5,
        };
        unsafe {
            SetTextColor(hdc, rgb(0x94, 0xA3, 0xB8));
            DrawTextW(
                hdc,
                hint_wide.as_ptr(),
                hint_wide.len() as i32,
                &mut hint_rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }

        if !old_font.is_null() {
            unsafe {
                SelectObject(hdc, old_font);
            }
        }
        if !hint_font.is_null() {
            unsafe {
                DeleteObject(hint_font as HGDIOBJ);
            }
        }
        if !header_font.is_null() {
            unsafe {
                DeleteObject(header_font as HGDIOBJ);
            }
        }
        unsafe {
            DeleteObject(inner_border_brush as HGDIOBJ);
            DeleteObject(outer_border_brush as HGDIOBJ);
            DeleteObject(bg_brush as HGDIOBJ);
        }
    }

    pub struct Win32TeachWindow {
        hwnd: HWND,
        state: Box<TeachPopupWinState>,
    }

    impl Win32TeachWindow {
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        pub fn new(hinst: HINSTANCE, on_event: TeachEventCallback, cb_ctx: *mut c_void) -> Self {
            ensure_teach_class_registered(hinst);
            let edit_bg_brush = unsafe { CreateSolidBrush(rgb(0x0F, 0x13, 0x1A)) };
            let edit_font = create_ui_font(-15, FW_NORMAL);

            let empty_title = [0u16; 1];
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                    teach_class_name_wide().as_ptr(),
                    empty_title.as_ptr(),
                    WS_POPUP | WS_CLIPCHILDREN,
                    0,
                    0,
                    super::TEACH_POPUP_WIDTH_PX,
                    super::TEACH_POPUP_HEIGHT_PX,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    hinst,
                    ptr::null_mut(),
                )
            };

            let edit_hwnd = if !hwnd.is_null() {
                unsafe {
                    CreateWindowExW(
                        0,
                        edit_class_name_wide().as_ptr(),
                        empty_title.as_ptr(),
                        WS_CHILD | WS_VISIBLE | ES_LEFT | ES_AUTOHSCROLL,
                        13,
                        31,
                        super::TEACH_POPUP_WIDTH_PX - 26,
                        24,
                        hwnd,
                        ptr::null_mut(),
                        hinst,
                        ptr::null_mut(),
                    )
                }
            } else {
                ptr::null_mut()
            };

            let mut state = Box::new(TeachPopupWinState {
                popup_hwnd: hwnd,
                edit_hwnd,
                orig_edit_proc: 0,
                edit_bg_brush,
                edit_font,
                header_text: String::new(),
                width: super::TEACH_POPUP_WIDTH_PX,
                height: super::TEACH_POPUP_HEIGHT_PX,
                closing: true,
                on_event: Some(on_event),
                cb_ctx,
            });

            if !hwnd.is_null() {
                let state_ptr = (&mut *state as *mut TeachPopupWinState) as isize;
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr);
                }
                if !edit_hwnd.is_null() {
                    unsafe {
                        if !edit_font.is_null() {
                            let _ = SendMessageW(edit_hwnd, WM_SETFONT, edit_font as WPARAM, 1);
                        }
                        let margins: LPARAM = (4 << 16) | 4;
                        let _ = SendMessageW(
                            edit_hwnd,
                            EM_SETMARGINS,
                            EC_LEFTMARGIN | EC_RIGHTMARGIN,
                            margins,
                        );
                        SetWindowLongPtrW(edit_hwnd, GWLP_USERDATA, state_ptr);
                        state.orig_edit_proc = SetWindowLongPtrW(
                            edit_hwnd,
                            GWLP_WNDPROC,
                            edit_subclass_proc as *const () as isize,
                        );
                    }
                }
            }

            Self { hwnd, state }
        }

        pub fn show(&mut self, layout: &TeachPopupLayout, initial_text: &str) {
            if self.hwnd.is_null() || self.state.edit_hwnd.is_null() {
                return;
            }
            self.state.closing = true;
            self.state.header_text.clone_from(&layout.header_text);
            self.state.width = layout.width;
            self.state.height = layout.height;
            let state_ptr = (&mut *self.state as *mut TeachPopupWinState) as isize;
            let init_wide = to_wide_z(initial_text);
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, state_ptr);
                SetWindowLongPtrW(self.state.edit_hwnd, GWLP_USERDATA, state_ptr);
                let _ = SetWindowTextW(self.state.edit_hwnd, init_wide.as_ptr());
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    layout.x,
                    layout.y,
                    layout.width,
                    layout.height,
                    SWP_SHOWWINDOW,
                );
                let _ = InvalidateRect(self.hwnd, ptr::null(), 1);
                let _ = SetFocus(self.state.edit_hwnd);
                let _ = SendMessageW(self.state.edit_hwnd, EM_SETSEL, 0, -1);
            }
            self.state.closing = false;
        }

        pub fn hide(&mut self) {
            self.state.closing = true;
            if !self.hwnd.is_null() {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
            }
        }
    }

    impl Drop for Win32TeachWindow {
        fn drop(&mut self) {
            self.state.closing = true;
            self.state.on_event = None;
            if !self.state.edit_hwnd.is_null() {
                unsafe {
                    SetWindowLongPtrW(self.state.edit_hwnd, GWLP_USERDATA, 0);
                    if self.state.orig_edit_proc != 0 {
                        SetWindowLongPtrW(
                            self.state.edit_hwnd,
                            GWLP_WNDPROC,
                            self.state.orig_edit_proc,
                        );
                    }
                }
                self.state.edit_hwnd = ptr::null_mut();
            }
            if !self.hwnd.is_null() {
                unsafe {
                    SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                    let _ = DestroyWindow(self.hwnd);
                }
                self.hwnd = ptr::null_mut();
            }
            if !self.state.edit_font.is_null() {
                unsafe {
                    let _ = DeleteObject(self.state.edit_font as HGDIOBJ);
                }
                self.state.edit_font = ptr::null_mut();
            }
            if !self.state.edit_bg_brush.is_null() {
                unsafe {
                    let _ = DeleteObject(self.state.edit_bg_brush as HGDIOBJ);
                }
                self.state.edit_bg_brush = ptr::null_mut();
            }
        }
    }

    pub fn query_focus_and_foreground_hwnds() -> (HWND, HWND) {
        unsafe { (GetFocus(), GetForegroundWindow()) }
    }

    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    pub fn restore_host_window_focus(host_focus_hwnd: HWND, host_fg_hwnd: HWND) {
        unsafe {
            if !host_fg_hwnd.is_null() && GetForegroundWindow() != host_fg_hwnd {
                let _ = SetForegroundWindow(host_fg_hwnd);
            }
            if !host_focus_hwnd.is_null() {
                let _ = SetFocus(host_focus_hwnd);
            }
        }
    }

    /// Resolves a reliable caret screen rectangle, falling back to `GetGUIThreadInfo` or the
    /// active host window center if `ITfContextView::GetTextExt` returned an uninitialized rect.
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    pub fn resolve_best_caret_rect(current: ScreenRect, host_hwnd: HWND) -> ScreenRect {
        let is_placeholder = current.left == 100
            && current.top == 100
            && current.right == 102
            && current.bottom == 124;
        let is_empty = current.right <= current.left && current.bottom <= current.top;
        if !is_placeholder && !is_empty {
            return current;
        }

        let mut gti = GUITHREADINFO {
            cb_size: std::mem::size_of::<GUITHREADINFO>() as DWORD,
            flags: 0,
            hwnd_active: ptr::null_mut(),
            hwnd_focus: ptr::null_mut(),
            hwnd_capture: ptr::null_mut(),
            hwnd_menu_owner: ptr::null_mut(),
            hwnd_move_size: ptr::null_mut(),
            hwnd_caret: ptr::null_mut(),
            rc_caret: RECT::default(),
        };
        if unsafe { GetGUIThreadInfo(0, &mut gti) } != 0
            && !gti.hwnd_caret.is_null()
            && (gti.rc_caret.right > gti.rc_caret.left || gti.rc_caret.bottom > gti.rc_caret.top)
        {
            let mut tl = POINT {
                x: gti.rc_caret.left,
                y: gti.rc_caret.top,
            };
            let mut br = POINT {
                x: gti.rc_caret.right,
                y: gti.rc_caret.bottom,
            };
            unsafe {
                let _ = ClientToScreen(gti.hwnd_caret, &mut tl);
                let _ = ClientToScreen(gti.hwnd_caret, &mut br);
            }
            return ScreenRect::new(tl.x, tl.y, br.x.max(tl.x + 2), br.y.max(tl.y + 20));
        }

        let target = if !host_hwnd.is_null() {
            host_hwnd
        } else {
            unsafe { GetForegroundWindow() }
        };
        if !target.is_null() {
            let mut wrc = RECT::default();
            if unsafe { GetWindowRect(target, &mut wrc) } != 0 && wrc.right > wrc.left {
                let cx = wrc.left + (wrc.right - wrc.left) / 3;
                let cy = wrc.top + (wrc.bottom - wrc.top) / 3;
                return ScreenRect::new(cx, cy, cx + 4, cy + 24);
            }
        }
        current
    }

    /// Fallback UTF-16 Unicode text injector (`KEYEVENTF_UNICODE`) used if a non-TSF host window
    /// rejects `ITfContext::RequestEditSession` after focus restoration.
    pub fn send_unicode_text_via_sendinput(text: &str) {
        let units: Vec<u16> = text.encode_utf16().collect();
        if units.is_empty() {
            return;
        }
        let mut inputs: Vec<INPUT> = Vec::with_capacity(units.len() * 2);
        for code_unit in units {
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                u: INPUTUNION {
                    ki: KEYBDINPUT {
                        w_vk: 0,
                        w_scan: code_unit,
                        dw_flags: KEYEVENTF_UNICODE,
                        time: 0,
                        dw_extra_info: 0,
                    },
                },
            });
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                u: INPUTUNION {
                    ki: KEYBDINPUT {
                        w_vk: 0,
                        w_scan: code_unit,
                        dw_flags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                        time: 0,
                        dw_extra_info: 0,
                    },
                },
            });
        }
        unsafe {
            let _ = SendInput(
                inputs.len() as UINT,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key_mapper::{VK_CONTROL, VK_LCONTROL};

    #[test]
    fn ctrl_double_tap_triggers_only_when_composing_and_ignores_chords_or_holds() {
        let mut det = CtrlDoubleTapDetector::new();
        let t0 = Instant::now();

        // 1. Idle (`composing == false`): double-tap Ctrl must NEVER trigger!
        assert!(!det.on_test_key_down(VK_CONTROL, false, KeyModifiers::ctrl(), false, false, t0));
        det.on_test_key_up(VK_CONTROL, false, false, t0 + Duration::from_millis(60));
        assert!(!det.on_test_key_down(
            VK_CONTROL,
            false,
            KeyModifiers::ctrl(),
            false,
            false,
            t0 + Duration::from_millis(140)
        ));

        // 2. Composing chord (`Ctrl + J`): pressing `J` cancels tap detection!
        det.reset();
        assert!(!det.on_test_key_down(VK_CONTROL, false, KeyModifiers::ctrl(), true, false, t0));
        assert!(!det.on_test_key_down(
            b'J' as u16,
            false,
            KeyModifiers::ctrl(),
            true,
            false,
            t0 + Duration::from_millis(40)
        ));
        det.on_test_key_up(VK_CONTROL, true, false, t0 + Duration::from_millis(80));
        assert!(!det.on_test_key_down(
            VK_CONTROL,
            false,
            KeyModifiers::ctrl(),
            true,
            false,
            t0 + Duration::from_millis(150)
        ));

        // 3. Long hold (`> 350 ms`) with auto-repeats: must NOT trigger!
        det.reset();
        assert!(!det.on_test_key_down(VK_LCONTROL, false, KeyModifiers::ctrl(), true, false, t0));
        assert!(!det.on_test_key_down(
            VK_LCONTROL,
            true,
            KeyModifiers::ctrl(),
            true,
            false,
            t0 + Duration::from_millis(200)
        ));
        det.on_test_key_up(VK_LCONTROL, true, false, t0 + Duration::from_millis(500));
        assert!(!det.on_test_key_down(
            VK_LCONTROL,
            false,
            KeyModifiers::ctrl(),
            true,
            false,
            t0 + Duration::from_millis(580)
        ));

        // 4. Clean double-tap while composing: arms on 2nd OnTestKeyDown and consumes on OnKeyDown!
        det.reset();
        assert!(!det.on_test_key_down(VK_CONTROL, false, KeyModifiers::ctrl(), true, false, t0));
        det.on_test_key_up(VK_CONTROL, true, false, t0 + Duration::from_millis(75));
        let t_second = t0 + Duration::from_millis(180);
        assert!(det.on_test_key_down(
            VK_CONTROL,
            false,
            KeyModifiers::ctrl(),
            true,
            false,
            t_second
        ));
        assert!(det.consume_armed_on_key_down(VK_CONTROL, t_second + Duration::from_millis(2)));
        assert!(!det.consume_armed_on_key_down(VK_CONTROL, t_second + Duration::from_millis(3)));
    }

    #[test]
    fn teach_popup_layout_places_to_the_side_and_flips_at_edges() {
        let work = ScreenRect::new(0, 0, 1920, 1040);
        let caret = ScreenRect::new(400, 260, 456, 284);
        let lay = TeachPopupLayout::compute(caret, None, work, "garoa");
        assert!(lay.placed_to_side);
        assert_eq!(lay.x, 456 + TEACH_POPUP_SIDE_GAP_PX);
        assert_eq!(lay.y, 256);
        assert!(lay.header_text.contains("garoa"));

        // Near right edge -> flips to the left side of the caret/composition!
        let right_caret = ScreenRect::new(1700, 300, 1890, 324);
        let flipped_left = TeachPopupLayout::compute(right_caret, None, work, "kawakami");
        assert!(flipped_left.placed_to_side);
        assert_eq!(
            flipped_left.x,
            1700 - TEACH_POPUP_WIDTH_PX - TEACH_POPUP_SIDE_GAP_PX
        );
    }
}
