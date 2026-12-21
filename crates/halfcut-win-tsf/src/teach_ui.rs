//! Double-`Ctrl` inline correction & user-feedback popup (`TeachPopupLayout`,
//! `CtrlDoubleTapDetector`, and zero-dependency Windows 11 Fluent Obsidian floating card
//! with one-click `[F6 かな] [F7 カナ] [F8 半ｶﾅ] [F9 全英] [F10 半英]` forced conversion pills).

use std::time::{Duration, Instant};

use crate::candidate_ui::{CandidatePopupLayout, ScreenRect};
use crate::key_mapper::{KeyModifiers, is_ctrl_vk};
use crate::win32_theme::{BASE_DPI, scale_px};

/// Maximum press-to-release duration for a single clean `Ctrl` tap.
pub const CTRL_TAP_MAX_HOLD: Duration = Duration::from_millis(350);
/// Maximum release-to-second-press gap for a `Ctrl` double-tap.
pub const CTRL_DOUBLE_TAP_MAX_GAP: Duration = Duration::from_millis(380);
/// Grace window keeping an armed second-tap alive between `OnTestKeyDown` and `OnKeyDown`.
const CTRL_ARMED_GRACE: Duration = Duration::from_millis(150);

pub const TEACH_POPUP_WIDTH_PX: i32 = 396;
pub const TEACH_POPUP_HEIGHT_PX: i32 = 156;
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
    pub raw_keys: String,
    pub header_text: String,
    pub badge_text: String,
    pub context_text: String,
    pub dpi: u32,
    pub placed_to_side: bool,
}

fn truncate_middle_ellipsis(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() > max_chars {
        let keep = max_chars.saturating_sub(1);
        let prefix: String = trimmed.chars().take(keep).collect();
        format!("{prefix}…")
    } else {
        trimmed.to_string()
    }
}

impl TeachPopupLayout {
    /// Places the 96-DPI feedback input card directly beside (`caret_rect.right + 10`, or beside an
    /// active candidate popup), flipping to the left or below when constrained by `work_area`.
    pub fn compute(
        caret_rect: ScreenRect,
        candidate_popup: Option<&CandidatePopupLayout>,
        work_area: ScreenRect,
        raw_keys: &str,
    ) -> Self {
        Self::compute_for_session(
            caret_rect,
            candidate_popup,
            work_area,
            raw_keys,
            "",
            BASE_DPI,
        )
    }

    /// Per-Monitor DPI-aware placement including both typed `raw_keys` and prior `initial_surface`.
    pub fn compute_for_session(
        caret_rect: ScreenRect,
        candidate_popup: Option<&CandidatePopupLayout>,
        work_area: ScreenRect,
        raw_keys: &str,
        initial_surface: &str,
        dpi: u32,
    ) -> Self {
        let eff_dpi = if dpi == 0 { BASE_DPI } else { dpi };
        let width = scale_px(TEACH_POPUP_WIDTH_PX, eff_dpi);
        let height = scale_px(TEACH_POPUP_HEIGHT_PX, eff_dpi);
        let side_gap = scale_px(TEACH_POPUP_SIDE_GAP_PX, eff_dpi);
        let vert_gap = scale_px(6, eff_dpi);

        let display_key = truncate_middle_ellipsis(raw_keys, 22);
        let trimmed_surf = initial_surface.trim();
        let context_text = if !trimmed_surf.is_empty() && trimmed_surf != raw_keys.trim() {
            let display_surf = truncate_middle_ellipsis(trimmed_surf, 14);
            format!("{display_key}  →  {display_surf}")
        } else {
            display_key.clone()
        };
        let badge_text = "✦ 訂正・学習".to_string();
        let header_text = format!("訂正・学習  [{context_text}]");

        let valid_work = work_area.width() > 0 && work_area.height() > 0;
        let anchor_right = candidate_popup
            .map(|p| p.x + p.width)
            .unwrap_or(caret_rect.right);
        let anchor_left = candidate_popup.map(|p| p.x).unwrap_or(caret_rect.left);
        let anchor_top = candidate_popup
            .map(|p| p.y)
            .unwrap_or(caret_rect.top.saturating_sub(scale_px(4, eff_dpi)));

        let mut x = anchor_right + side_gap;
        let mut y = anchor_top;
        let mut placed_to_side = true;

        if valid_work {
            if x + width > work_area.right {
                let left_x = anchor_left - width - side_gap;
                if left_x >= work_area.left {
                    x = left_x;
                } else {
                    placed_to_side = false;
                    x = (work_area.right - width).max(work_area.left);
                    y = caret_rect.bottom + vert_gap;
                }
            }
            if y + height > work_area.bottom {
                let above_y = caret_rect.top - height - vert_gap;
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
            raw_keys: raw_keys.trim().to_string(),
            header_text,
            badge_text,
            context_text,
            dpi: eff_dpi,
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
    use crate::key_mapper::{
        VK_CONTROL, VK_ESCAPE, VK_F6, VK_F7, VK_F8, VK_F9, VK_F10, VK_OEM_1, VK_OEM_PLUS, VK_RETURN,
    };
    use crate::translit::{
        TeachQuickMode, detect_matching_quick_mode, translit_full_ascii, translit_half_ascii,
        translit_half_katakana, translit_hiragana, translit_katakana,
    };
    use crate::win32_theme::win32_gdi::{
        BOOL, COL_ACCENT_CYAN, COL_BADGE_ACTIVE_BORDER, COL_BADGE_ACTIVE_FILL,
        COL_BADGE_IDLE_BORDER, COL_BADGE_IDLE_FILL, COL_BTN_PRIMARY_BORDER, COL_BTN_PRIMARY_FILL,
        COL_BTN_PRIMARY_HOVER_FILL, COL_BTN_SECONDARY_BORDER, COL_BTN_SECONDARY_FILL,
        COL_BTN_SECONDARY_HOVER_BORDER, COL_BTN_SECONDARY_HOVER_FILL, COL_CARD_BG, COL_CARD_BORDER,
        COL_TEXT_BRIGHT, COL_TEXT_MUTED, COL_TEXT_PRIMARY, COL_TEXT_SECONDARY, COL_WELL_BG,
        COL_WELL_GLOW_BORDER, COL_WELL_GLOW_FILL, COLORREF, CS_DROPSHADOW, DWORD, HBRUSH, HCURSOR,
        HDC, HFONT, HGDIOBJ, HICON, HWND, POINT, RECT, UINT, apply_win11_popup_chrome,
        create_cleartype_ui_font, draw_round_pill, load_arrow_cursor, load_hand_cursor,
        paint_double_buffered, to_wide_z,
    };
    use crate::win32_theme::{BASE_DPI, scale_px};

    type HINSTANCE = *mut c_void;
    type ATOM = u16;
    type WORD = u16;
    type WPARAM = usize;
    type LPARAM = isize;
    type LRESULT = isize;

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
    const SWP_NOZORDER: UINT = 0x0004;
    const SWP_NOACTIVATE: UINT = 0x0010;
    const SWP_SHOWWINDOW: UINT = 0x0040;

    const WM_SETFOCUS: UINT = 0x0007;
    const WM_KILLFOCUS: UINT = 0x0008;
    const WM_PAINT: UINT = 0x000F;
    const WM_ERASEBKGND: UINT = 0x0014;
    const WM_SETCURSOR: UINT = 0x0020;
    const WM_SETFONT: UINT = 0x0030;
    const WM_KEYDOWN: UINT = 0x0100;
    const WM_CHAR: UINT = 0x0102;
    const WM_SYSKEYDOWN: UINT = 0x0104;
    const WM_COMMAND: UINT = 0x0111;
    const WM_CTLCOLOREDIT: UINT = 0x0133;
    const WM_MOUSEMOVE: UINT = 0x0200;
    const WM_LBUTTONDOWN: UINT = 0x0201;
    const WM_MOUSELEAVE: UINT = 0x02A3;

    const EN_CHANGE: usize = 0x0300;
    const HTCLIENT: isize = 1;
    const TME_LEAVE: DWORD = 0x0000_0002;

    const EM_SETSEL: UINT = 0x00B1;
    const EM_SETMARGINS: UINT = 0x00D3;
    const EC_LEFTMARGIN: WPARAM = 0x0001;
    const EC_RIGHTMARGIN: WPARAM = 0x0002;

    const WM_APP_TEACH_SUBMIT: UINT = 0x8000 + 0x41;
    const WM_APP_TEACH_CANCEL: UINT = 0x8000 + 0x42;
    const WM_APP_TEACH_DISMISS: UINT = 0x8000 + 0x43;

    const TRANSPARENT: i32 = 1;
    const DT_LEFT: UINT = 0x0000;
    const DT_CENTER: UINT = 0x0001;
    const DT_VCENTER: UINT = 0x0004;
    const DT_SINGLELINE: UINT = 0x0020;
    const DT_NOPREFIX: UINT = 0x0800;
    const DT_END_ELLIPSIS: UINT = 0x8000;

    const FW_NORMAL: i32 = 400;
    const FW_SEMIBOLD: i32 = 600;

    const GWLP_WNDPROC: i32 = -4;
    const GWLP_USERDATA: i32 = -21;

    const INPUT_KEYBOARD: DWORD = 1;
    const KEYEVENTF_KEYUP: DWORD = 0x0002;
    const KEYEVENTF_UNICODE: DWORD = 0x0004;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum HoverTarget {
        None,
        QuickPill(TeachQuickMode),
        Cancel,
        Submit,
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
    struct TRACKMOUSEEVENT {
        cb_size: DWORD,
        dw_flags: DWORD,
        hwnd_track: HWND,
        dw_hover_time: DWORD,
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
        fn TrackMouseEvent(lp_event_track: *mut TRACKMOUSEEVENT) -> BOOL;
        fn SetCursor(h_cursor: HCURSOR) -> HCURSOR;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateSolidBrush(color: COLORREF) -> HBRUSH;
        fn DeleteObject(ho: HGDIOBJ) -> BOOL;
        fn SelectObject(hdc: HDC, h: HGDIOBJ) -> HGDIOBJ;
        fn SetBkMode(hdc: HDC, mode: i32) -> i32;
        fn SetBkColor(hdc: HDC, color: COLORREF) -> COLORREF;
        fn SetTextColor(hdc: HDC, color: COLORREF) -> COLORREF;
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

    #[derive(Clone, Copy)]
    struct CardMetrics {
        badge_rc: RECT,
        context_rc: RECT,
        well_glow_rc: RECT,
        well_rc: RECT,
        chevron_rc: RECT,
        edit_x: i32,
        edit_y: i32,
        edit_w: i32,
        edit_h: i32,
        quick_pills: [(TeachQuickMode, RECT); 5],
        footer_note_rc: RECT,
        cancel_btn_rc: RECT,
        submit_btn_rc: RECT,
    }

    impl CardMetrics {
        fn compute(width: i32, height: i32, dpi: u32) -> Self {
            let d = if dpi == 0 { BASE_DPI } else { dpi };
            let pad_x = scale_px(14, d);
            let badge_top = scale_px(11, d);
            let badge_h = scale_px(22, d);
            let badge_w = scale_px(94, d);
            let badge_rc = RECT {
                left: pad_x,
                top: badge_top,
                right: pad_x + badge_w,
                bottom: badge_top + badge_h,
            };
            let context_rc = RECT {
                left: badge_rc.right + scale_px(10, d),
                top: badge_top,
                right: (width - pad_x).max(badge_rc.right + scale_px(20, d)),
                bottom: badge_top + badge_h,
            };

            let well_top = scale_px(40, d);
            let well_bottom = scale_px(80, d);
            let well_rc = RECT {
                left: pad_x,
                top: well_top,
                right: width - pad_x,
                bottom: well_bottom,
            };
            let glow_pad = scale_px(1, d).max(1);
            let well_glow_rc = RECT {
                left: well_rc.left - glow_pad,
                top: well_rc.top - glow_pad,
                right: well_rc.right + glow_pad,
                bottom: well_rc.bottom + glow_pad,
            };
            let chevron_rc = RECT {
                left: well_rc.left + scale_px(10, d),
                top: well_rc.top,
                right: well_rc.left + scale_px(24, d),
                bottom: well_rc.bottom,
            };
            let edit_x = well_rc.left + scale_px(24, d);
            let edit_h = scale_px(24, d);
            let edit_y = well_rc.top + ((well_rc.bottom - well_rc.top) - edit_h) / 2;
            let edit_w = (well_rc.right - scale_px(10, d) - edit_x).max(scale_px(60, d));

            // 5 Quick Forced-Conversion Pills (`[F6 かな] [F7 カナ] [F8 半ｶﾅ] [F9 全英] [F10 半英]`)
            let pill_top = scale_px(88, d);
            let pill_h = scale_px(23, d);
            let pill_gap = scale_px(5, d);
            let total_pill_w = (width - pad_x * 2 - pill_gap * 4).max(100);
            let single_pill_w = total_pill_w / 5;
            let mut quick_pills = [(TeachQuickMode::Hiragana, RECT::default()); 5];
            for (idx, &qm) in TeachQuickMode::ALL.iter().enumerate() {
                let left = pad_x + (idx as i32) * (single_pill_w + pill_gap);
                let right = if idx == 4 {
                    (width - pad_x).max(left + single_pill_w)
                } else {
                    left + single_pill_w
                };
                quick_pills[idx] = (
                    qm,
                    RECT {
                        left,
                        top: pill_top,
                        right,
                        bottom: pill_top + pill_h,
                    },
                );
            }

            let btn_h = scale_px(25, d);
            let btn_bottom = height - scale_px(10, d);
            let btn_top = btn_bottom - btn_h;
            let submit_w = scale_px(116, d);
            let cancel_w = scale_px(74, d);
            let btn_gap = scale_px(8, d);

            let submit_btn_rc = RECT {
                left: width - pad_x - submit_w,
                top: btn_top,
                right: width - pad_x,
                bottom: btn_bottom,
            };
            let cancel_btn_rc = RECT {
                left: submit_btn_rc.left - btn_gap - cancel_w,
                top: btn_top,
                right: submit_btn_rc.left - btn_gap,
                bottom: btn_bottom,
            };
            let footer_note_rc = RECT {
                left: pad_x + scale_px(2, d),
                top: btn_top,
                right: (cancel_btn_rc.left - scale_px(8, d)).max(pad_x + scale_px(16, d)),
                bottom: btn_bottom,
            };

            Self {
                badge_rc,
                context_rc,
                well_glow_rc,
                well_rc,
                chevron_rc,
                edit_x,
                edit_y,
                edit_w,
                edit_h,
                quick_pills,
                footer_note_rc,
                cancel_btn_rc,
                submit_btn_rc,
            }
        }
    }

    struct TeachPopupWinState {
        popup_hwnd: HWND,
        edit_hwnd: HWND,
        orig_edit_proc: isize,
        edit_bg_brush: HBRUSH,
        edit_font: HFONT,
        edit_font_dpi: u32,
        raw_keys: String,
        badge_text: String,
        context_text: String,
        active_quick_mode: Option<TeachQuickMode>,
        full_ascii_cycle: u8,
        half_ascii_cycle: u8,
        width: i32,
        height: i32,
        dpi: u32,
        has_dwm_border: bool,
        hover: HoverTarget,
        tracking_mouse: bool,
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
            style: CS_DROPSHADOW,
            lpfn_wnd_proc: teach_wnd_proc,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: ptr::null_mut(),
            h_cursor: load_arrow_cursor(),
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

    fn apply_quick_mode_to_edit(state: &mut TeachPopupWinState, mode: TeachQuickMode) {
        if state.raw_keys.is_empty() || state.edit_hwnd.is_null() {
            return;
        }
        let converted = match mode {
            TeachQuickMode::Hiragana => translit_hiragana(&state.raw_keys),
            TeachQuickMode::Katakana => translit_katakana(&state.raw_keys),
            TeachQuickMode::HalfKatakana => translit_half_katakana(&state.raw_keys),
            TeachQuickMode::FullAscii => {
                let step = if state.active_quick_mode == Some(TeachQuickMode::FullAscii) {
                    state.full_ascii_cycle.wrapping_add(1)
                } else {
                    0
                };
                state.full_ascii_cycle = step;
                translit_full_ascii(&state.raw_keys, step)
            }
            TeachQuickMode::HalfAscii => {
                let step = if state.active_quick_mode == Some(TeachQuickMode::HalfAscii) {
                    state.half_ascii_cycle.wrapping_add(1)
                } else {
                    0
                };
                state.half_ascii_cycle = step;
                translit_half_ascii(&state.raw_keys, step)
            }
        };
        state.active_quick_mode = Some(mode);
        let wide = to_wide_z(&converted);
        unsafe {
            let _ = SetWindowTextW(state.edit_hwnd, wide.as_ptr());
            let _ = SetFocus(state.edit_hwnd);
            let _ = SendMessageW(state.edit_hwnd, EM_SETSEL, 0, -1);
            let _ = InvalidateRect(state.popup_hwnd, ptr::null(), 0);
        }
    }

    fn hit_test_target(state: &TeachPopupWinState, x: i32, y: i32) -> HoverTarget {
        let m = CardMetrics::compute(state.width, state.height, state.dpi);
        if m.submit_btn_rc.contains(x, y) {
            return HoverTarget::Submit;
        }
        if m.cancel_btn_rc.contains(x, y) {
            return HoverTarget::Cancel;
        }
        for (qm, rc) in m.quick_pills {
            if rc.contains(x, y) {
                return HoverTarget::QuickPill(qm);
            }
        }
        HoverTarget::None
    }

    fn quick_mode_from_edit_vk(vk: u16, ctrl_down: bool) -> Option<TeachQuickMode> {
        if !ctrl_down {
            match vk {
                VK_F6 => return Some(TeachQuickMode::Hiragana),
                VK_F7 => return Some(TeachQuickMode::Katakana),
                VK_F8 => return Some(TeachQuickMode::HalfKatakana),
                VK_F9 => return Some(TeachQuickMode::FullAscii),
                VK_F10 => return Some(TeachQuickMode::HalfAscii),
                _ => {}
            }
        } else {
            match vk {
                x if x == b'J' as u16 || x == b'U' as u16 => {
                    return Some(TeachQuickMode::Hiragana);
                }
                x if x == b'K' as u16 || x == b'I' as u16 => {
                    return Some(TeachQuickMode::Katakana);
                }
                x if x == b'O' as u16 => return Some(TeachQuickMode::HalfKatakana),
                x if x == b'L' as u16 || x == b'P' as u16 => {
                    return Some(TeachQuickMode::FullAscii);
                }
                x if x == b'T' as u16 || x == VK_OEM_1 || x == VK_OEM_PLUS => {
                    return Some(TeachQuickMode::HalfAscii);
                }
                _ => {}
            }
        }
        None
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
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = (wparam & 0xFFFF) as u16;
                let ctrl_down = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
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
                if let Some(qm) = quick_mode_from_edit_vk(vk, ctrl_down) {
                    apply_quick_mode_to_edit(state, qm);
                    return 0;
                }
                if vk == b'A' as u16 && ctrl_down {
                    unsafe {
                        let _ = SendMessageW(hwnd, EM_SETSEL, 0, -1);
                    }
                    return 0;
                }
            }
            WM_CHAR => {
                // Suppress control characters for Enter (0x0D), Esc (0x1B), Ctrl+A (0x01),
                // and Ctrl+J/K/L/O/P/T/U (0x0A, 0x0B, 0x0C, 0x0F, 0x10, 0x14, 0x15).
                if matches!(
                    wparam,
                    0x01 | 0x09 | 0x0A | 0x0B | 0x0C | 0x0D | 0x0F | 0x10 | 0x14 | 0x15 | 0x1B
                ) {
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
            WM_COMMAND => {
                if !state_ptr.is_null() {
                    let notif = (wparam >> 16) & 0xFFFF;
                    if notif == EN_CHANGE {
                        let st = unsafe { &mut *state_ptr };
                        let cur_txt = read_edit_text(st.edit_hwnd);
                        let matched = detect_matching_quick_mode(&st.raw_keys, &cur_txt);
                        if matched != st.active_quick_mode {
                            st.active_quick_mode = matched;
                            unsafe {
                                let _ = InvalidateRect(hwnd, ptr::null(), 0);
                            }
                        }
                    }
                }
                0
            }
            WM_SETCURSOR => {
                if !state_ptr.is_null() && (lparam & 0xFFFF) == HTCLIENT {
                    let st = unsafe { &*state_ptr };
                    let cur = if st.hover != HoverTarget::None {
                        load_hand_cursor()
                    } else {
                        load_arrow_cursor()
                    };
                    if !cur.is_null() {
                        unsafe {
                            let _ = SetCursor(cur);
                        }
                        return 1;
                    }
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_MOUSEMOVE => {
                if !state_ptr.is_null() {
                    let st = unsafe { &mut *state_ptr };
                    let x = (lparam as i16) as i32;
                    let y = ((lparam >> 16) as i16) as i32;
                    let next_hover = hit_test_target(st, x, y);
                    if !st.tracking_mouse {
                        let mut tme = TRACKMOUSEEVENT {
                            cb_size: std::mem::size_of::<TRACKMOUSEEVENT>() as DWORD,
                            dw_flags: TME_LEAVE,
                            hwnd_track: hwnd,
                            dw_hover_time: 0,
                        };
                        if unsafe { TrackMouseEvent(&mut tme) } != 0 {
                            st.tracking_mouse = true;
                        }
                    }
                    if next_hover != st.hover {
                        st.hover = next_hover;
                        unsafe {
                            let _ = InvalidateRect(hwnd, ptr::null(), 0);
                        }
                    }
                }
                0
            }
            WM_MOUSELEAVE => {
                if !state_ptr.is_null() {
                    let st = unsafe { &mut *state_ptr };
                    st.tracking_mouse = false;
                    if st.hover != HoverTarget::None {
                        st.hover = HoverTarget::None;
                        unsafe {
                            let _ = InvalidateRect(hwnd, ptr::null(), 0);
                        }
                    }
                }
                0
            }
            WM_SETFOCUS => {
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
            WM_LBUTTONDOWN => {
                if !state_ptr.is_null() {
                    let st = unsafe { &mut *state_ptr };
                    if !st.closing {
                        let x = (lparam as i16) as i32;
                        let y = ((lparam >> 16) as i16) as i32;
                        match hit_test_target(st, x, y) {
                            HoverTarget::Submit => unsafe {
                                let _ = PostMessageW(hwnd, WM_APP_TEACH_SUBMIT, 0, 0);
                            },
                            HoverTarget::Cancel => unsafe {
                                let _ = PostMessageW(hwnd, WM_APP_TEACH_CANCEL, 0, 0);
                            },
                            HoverTarget::QuickPill(qm) => {
                                apply_quick_mode_to_edit(st, qm);
                            }
                            HoverTarget::None => {
                                if !st.edit_hwnd.is_null() {
                                    unsafe {
                                        let _ = SetFocus(st.edit_hwnd);
                                    }
                                }
                            }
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
                        SetTextColor(hdc, COL_TEXT_BRIGHT);
                        SetBkColor(hdc, COL_WELL_BG);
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
                    let st = unsafe { &*state_ptr };
                    paint_double_buffered(hdc, st.width, st.height, |mem_dc| {
                        paint_teach_card(mem_dc, st);
                    });
                }
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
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
        let dpi = if state.dpi == 0 { BASE_DPI } else { state.dpi };
        let m = CardMetrics::compute(state.width, state.height, dpi);

        let full_rc = RECT {
            left: 0,
            top: 0,
            right: state.width,
            bottom: state.height,
        };

        let bg_brush = unsafe { CreateSolidBrush(COL_CARD_BG) };
        unsafe {
            FillRect(hdc, &full_rc, bg_brush);
            let _ = DeleteObject(bg_brush as HGDIOBJ);
        }
        if !state.has_dwm_border {
            let border_brush = unsafe { CreateSolidBrush(COL_CARD_BORDER) };
            unsafe {
                FrameRect(hdc, &full_rc, border_brush);
                let _ = DeleteObject(border_brush as HGDIOBJ);
            }
        }
        unsafe {
            SetBkMode(hdc, TRANSPARENT);
        }

        // 1. Header pill badge (`✦ 訂正・学習`) + context preview (`garoa  →  ガロア`)
        draw_round_pill(
            hdc,
            m.badge_rc,
            scale_px(6, dpi),
            COL_BADGE_ACTIVE_FILL,
            COL_BADGE_ACTIVE_BORDER,
            1,
        );

        let font_badge = create_cleartype_ui_font(scale_px(-12, dpi), FW_SEMIBOLD);
        let font_chevron = create_cleartype_ui_font(scale_px(-17, dpi), FW_SEMIBOLD);
        let font_pill = create_cleartype_ui_font(scale_px(-11, dpi), FW_SEMIBOLD);
        let font_note = create_cleartype_ui_font(scale_px(-11, dpi), FW_NORMAL);
        let font_btn = create_cleartype_ui_font(scale_px(-12, dpi), FW_SEMIBOLD);

        let old_font = if !font_badge.is_null() {
            unsafe { SelectObject(hdc, font_badge as HGDIOBJ) }
        } else {
            ptr::null_mut()
        };

        let mut badge_text_rc = m.badge_rc;
        let badge_wide: Vec<u16> = state.badge_text.encode_utf16().collect();
        unsafe {
            SetTextColor(hdc, COL_ACCENT_CYAN);
            let _ = DrawTextW(
                hdc,
                badge_wide.as_ptr(),
                badge_wide.len() as i32,
                &mut badge_text_rc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }

        let mut ctx_rc = m.context_rc;
        let ctx_wide: Vec<u16> = state.context_text.encode_utf16().collect();
        unsafe {
            SetTextColor(hdc, COL_TEXT_SECONDARY);
            let _ = DrawTextW(
                hdc,
                ctx_wide.as_ptr(),
                ctx_wide.len() as i32,
                &mut ctx_rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        }

        // 2. Elevated Obsidian input well with soft focus glow & left prompt chevron `›`
        draw_round_pill(
            hdc,
            m.well_glow_rc,
            scale_px(8, dpi),
            COL_WELL_GLOW_FILL,
            COL_WELL_GLOW_BORDER,
            1,
        );
        draw_round_pill(
            hdc,
            m.well_rc,
            scale_px(7, dpi),
            COL_WELL_BG,
            COL_ACCENT_CYAN,
            1,
        );

        let mut chev_rc = m.chevron_rc;
        let chev_wide: Vec<u16> = "›".encode_utf16().collect();
        unsafe {
            if !font_chevron.is_null() {
                let _ = SelectObject(hdc, font_chevron as HGDIOBJ);
            }
            SetTextColor(hdc, COL_ACCENT_CYAN);
            let _ = DrawTextW(
                hdc,
                chev_wide.as_ptr(),
                chev_wide.len() as i32,
                &mut chev_rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }

        // 3. Quick Forced-Conversion Pill Bar (`[F6 かな] [F7 カナ] [F8 半ｶﾅ] [F9 全英] [F10 半英]`)
        let pill_radius = scale_px(5, dpi);
        unsafe {
            if !font_pill.is_null() {
                let _ = SelectObject(hdc, font_pill as HGDIOBJ);
            }
        }
        for (qm, rc) in m.quick_pills {
            let is_active = state.active_quick_mode == Some(qm);
            let is_hovered = state.hover == HoverTarget::QuickPill(qm);
            let (fill, border, text_col) = if is_active {
                (COL_BADGE_ACTIVE_FILL, COL_ACCENT_CYAN, COL_ACCENT_CYAN)
            } else if is_hovered {
                (
                    COL_BTN_SECONDARY_HOVER_FILL,
                    COL_BTN_SECONDARY_HOVER_BORDER,
                    COL_TEXT_BRIGHT,
                )
            } else {
                (
                    COL_BADGE_IDLE_FILL,
                    COL_BADGE_IDLE_BORDER,
                    COL_TEXT_SECONDARY,
                )
            };
            draw_round_pill(hdc, rc, pill_radius, fill, border, 1);

            let mut text_rc = rc;
            let label_wide: Vec<u16> = qm.label().encode_utf16().collect();
            unsafe {
                SetTextColor(hdc, text_col);
                let _ = DrawTextW(
                    hdc,
                    label_wide.as_ptr(),
                    label_wide.len() as i32,
                    &mut text_rc,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            }
        }

        // 4. Footer caption + interactive hover/click Cancel & Primary Submit pill buttons
        let note_str = "次回から最優先で変換";
        let note_wide: Vec<u16> = note_str.encode_utf16().collect();
        let mut note_rc = m.footer_note_rc;
        unsafe {
            if !font_note.is_null() {
                let _ = SelectObject(hdc, font_note as HGDIOBJ);
            }
            SetTextColor(hdc, COL_TEXT_MUTED);
            let _ = DrawTextW(
                hdc,
                note_wide.as_ptr(),
                note_wide.len() as i32,
                &mut note_rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        }

        let btn_radius = scale_px(6, dpi);
        let cancel_hovered = state.hover == HoverTarget::Cancel;
        draw_round_pill(
            hdc,
            m.cancel_btn_rc,
            btn_radius,
            if cancel_hovered {
                COL_BTN_SECONDARY_HOVER_FILL
            } else {
                COL_BTN_SECONDARY_FILL
            },
            if cancel_hovered {
                COL_BTN_SECONDARY_HOVER_BORDER
            } else {
                COL_BTN_SECONDARY_BORDER
            },
            1,
        );

        let submit_hovered = state.hover == HoverTarget::Submit;
        draw_round_pill(
            hdc,
            m.submit_btn_rc,
            btn_radius,
            if submit_hovered {
                COL_BTN_PRIMARY_HOVER_FILL
            } else {
                COL_BTN_PRIMARY_FILL
            },
            if submit_hovered {
                COL_ACCENT_CYAN
            } else {
                COL_BTN_PRIMARY_BORDER
            },
            1,
        );

        let cancel_label: Vec<u16> = "Esc 戻る".encode_utf16().collect();
        let submit_label: Vec<u16> = "↵ 学習して確定".encode_utf16().collect();
        let mut cancel_text_rc = m.cancel_btn_rc;
        let mut submit_text_rc = m.submit_btn_rc;
        unsafe {
            if !font_btn.is_null() {
                let _ = SelectObject(hdc, font_btn as HGDIOBJ);
            }
            SetTextColor(
                hdc,
                if cancel_hovered {
                    COL_TEXT_BRIGHT
                } else {
                    COL_TEXT_PRIMARY
                },
            );
            let _ = DrawTextW(
                hdc,
                cancel_label.as_ptr(),
                cancel_label.len() as i32,
                &mut cancel_text_rc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );

            SetTextColor(hdc, COL_TEXT_BRIGHT);
            let _ = DrawTextW(
                hdc,
                submit_label.as_ptr(),
                submit_label.len() as i32,
                &mut submit_text_rc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );

            if !old_font.is_null() {
                let _ = SelectObject(hdc, old_font);
            }
            for f in [font_btn, font_note, font_pill, font_chevron, font_badge] {
                if !f.is_null() {
                    let _ = DeleteObject(f as HGDIOBJ);
                }
            }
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
            let edit_bg_brush = unsafe { CreateSolidBrush(COL_WELL_BG) };
            let edit_font = create_cleartype_ui_font(-16, FW_NORMAL);
            let m = CardMetrics::compute(
                super::TEACH_POPUP_WIDTH_PX,
                super::TEACH_POPUP_HEIGHT_PX,
                BASE_DPI,
            );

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

            let has_dwm_border = if !hwnd.is_null() {
                apply_win11_popup_chrome(hwnd, COL_CARD_BORDER)
            } else {
                false
            };

            let edit_hwnd = if !hwnd.is_null() {
                unsafe {
                    CreateWindowExW(
                        0,
                        edit_class_name_wide().as_ptr(),
                        empty_title.as_ptr(),
                        WS_CHILD | WS_VISIBLE | ES_LEFT | ES_AUTOHSCROLL,
                        m.edit_x,
                        m.edit_y,
                        m.edit_w,
                        m.edit_h,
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
                edit_font_dpi: BASE_DPI,
                raw_keys: String::new(),
                badge_text: "✦ 訂正・学習".to_string(),
                context_text: String::new(),
                active_quick_mode: None,
                full_ascii_cycle: 0,
                half_ascii_cycle: 0,
                width: super::TEACH_POPUP_WIDTH_PX,
                height: super::TEACH_POPUP_HEIGHT_PX,
                dpi: BASE_DPI,
                has_dwm_border,
                hover: HoverTarget::None,
                tracking_mouse: false,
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
                        let margins: LPARAM = (2 << 16) | 2;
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
            let dpi = if layout.dpi == 0 {
                BASE_DPI
            } else {
                layout.dpi
            };
            self.state.closing = true;
            self.state.hover = HoverTarget::None;
            self.state.tracking_mouse = false;
            self.state.raw_keys.clone_from(&layout.raw_keys);
            self.state.badge_text.clone_from(&layout.badge_text);
            self.state.context_text.clone_from(&layout.context_text);
            self.state.full_ascii_cycle = 0;
            self.state.half_ascii_cycle = 0;
            self.state.active_quick_mode =
                detect_matching_quick_mode(&layout.raw_keys, initial_text);
            self.state.width = layout.width;
            self.state.height = layout.height;
            self.state.dpi = dpi;

            if self.state.edit_font_dpi != dpi || self.state.edit_font.is_null() {
                let new_font = create_cleartype_ui_font(scale_px(-16, dpi), FW_NORMAL);
                if !new_font.is_null() {
                    let prev_font = self.state.edit_font;
                    self.state.edit_font = new_font;
                    self.state.edit_font_dpi = dpi;
                    unsafe {
                        let _ =
                            SendMessageW(self.state.edit_hwnd, WM_SETFONT, new_font as WPARAM, 0);
                        if !prev_font.is_null() {
                            let _ = DeleteObject(prev_font as HGDIOBJ);
                        }
                    }
                }
            }
            let m = CardMetrics::compute(layout.width, layout.height, dpi);
            let margin_px = (scale_px(2, dpi).clamp(1, 32)) as isize;
            let margins: LPARAM = (margin_px << 16) | margin_px;

            let state_ptr = (&mut *self.state as *mut TeachPopupWinState) as isize;
            let init_wide = to_wide_z(initial_text);
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, state_ptr);
                SetWindowLongPtrW(self.state.edit_hwnd, GWLP_USERDATA, state_ptr);
                let _ = SendMessageW(
                    self.state.edit_hwnd,
                    EM_SETMARGINS,
                    EC_LEFTMARGIN | EC_RIGHTMARGIN,
                    margins,
                );
                let _ = SetWindowPos(
                    self.state.edit_hwnd,
                    ptr::null_mut(),
                    m.edit_x,
                    m.edit_y,
                    m.edit_w,
                    m.edit_h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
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
                let _ = InvalidateRect(self.hwnd, ptr::null(), 0);
                let _ = SetFocus(self.state.edit_hwnd);
                let _ = SendMessageW(self.state.edit_hwnd, EM_SETSEL, 0, -1);
            }
            self.state.closing = false;
        }

        pub fn hide(&mut self) {
            self.state.closing = true;
            self.state.hover = HoverTarget::None;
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
        assert_eq!(lay.raw_keys, "garoa");
        assert!(lay.header_text.contains("garoa"));

        let right_caret = ScreenRect::new(1700, 300, 1890, 324);
        let flipped_left = TeachPopupLayout::compute(right_caret, None, work, "kawakami");
        assert!(flipped_left.placed_to_side);
        assert_eq!(
            flipped_left.x,
            1700 - TEACH_POPUP_WIDTH_PX - TEACH_POPUP_SIDE_GAP_PX
        );

        let session_lay =
            TeachPopupLayout::compute_for_session(caret, None, work, "garoa", "ガロア", 144);
        assert_eq!(session_lay.context_text, "garoa  →  ガロア");
        assert_eq!(session_lay.raw_keys, "garoa");
        assert_eq!(session_lay.width, scale_px(TEACH_POPUP_WIDTH_PX, 144));
        assert_eq!(session_lay.height, scale_px(TEACH_POPUP_HEIGHT_PX, 144));
    }
}
