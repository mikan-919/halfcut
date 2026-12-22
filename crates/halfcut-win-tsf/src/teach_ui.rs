//! Double-`Ctrl` inline correction & user-feedback detector, layout geometry, and Win32 focus/caret
//! helpers. Visual UI rendering is delegated to genuine Microsoft WinUI 3 (`halfcut_ui_host.exe`,
//! `TeachWindow.xaml` with `DesktopAcrylicBackdrop` and native WinUI 3 `TextBox`).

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

pub const TEACH_POPUP_WIDTH_PX: i32 = 416;
pub const TEACH_POPUP_HEIGHT_PX: i32 = 168;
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
        let badge_text = "訂正・学習".to_string();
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
pub mod win32_focus {
    use std::ptr;
    use std::sync::OnceLock;

    use crate::candidate_ui::ScreenRect;
    use crate::win32_theme::win32_dpi::{BOOL, DWORD, HWND, POINT, RECT, UINT};

    type WORD = u16;

    const ASFW_ANY: DWORD = 0xFFFF_FFFF;
    const INPUT_KEYBOARD: DWORD = 1;
    const KEYEVENTF_KEYUP: DWORD = 0x0002;
    const KEYEVENTF_UNICODE: DWORD = 0x0004;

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
        fn SetFocus(h_wnd: HWND) -> HWND;
        fn GetFocus() -> HWND;
        fn GetForegroundWindow() -> HWND;
        fn SetForegroundWindow(h_wnd: HWND) -> BOOL;
        fn AllowSetForegroundWindow(dw_process_id: DWORD) -> BOOL;
        fn GetGUIThreadInfo(id_thread: DWORD, pgui: *mut GUITHREADINFO) -> BOOL;
        fn ClientToScreen(h_wnd: HWND, lp_point: *mut POINT) -> BOOL;
        fn GetWindowRect(h_wnd: HWND, lp_rect: *mut RECT) -> BOOL;
        fn SendInput(c_inputs: UINT, p_inputs: *const INPUT, cb_size: i32) -> UINT;
    }

    /// Returns `true` when `halfcut_win_tsf.dll` is running inside `halfcut_ui_host.exe` itself
    /// (allowing Japanese IME input inside `TeachInputBox` while preventing recursive `Ctrl`×2).
    pub fn is_current_process_ui_host() -> bool {
        static IS_UI_HOST: OnceLock<bool> = OnceLock::new();
        *IS_UI_HOST.get_or_init(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| {
                    p.file_stem()
                        .map(|s| s.eq_ignore_ascii_case("halfcut_ui_host"))
                })
                .unwrap_or(false)
        })
    }

    /// Grants foreground activation permission to `halfcut_ui_host.exe` right before sending `ShowTeach`.
    pub fn grant_foreground_activation() {
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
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
