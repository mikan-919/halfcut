//! Platform-independent candidate popup & forced-mode HUD layout geometry + native Windows 11
//! Fluent Obsidian non-activating top-most GDI popup card (`WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`)
//! with interactive `[漢字] [かな] [カナ] [半ｶﾅ] [全英] [半英]` mode pills and clickable candidate rows.

use crate::translit::ForcedModeBadge;
use crate::win32_theme::{BASE_DPI, scale_px};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

pub const MAX_VISIBLE_CANDIDATES: usize = 9;
pub const POPUP_MODE_BAR_HEIGHT_PX: i32 = 30;
pub const POPUP_COMPACT_HUD_HEIGHT_PX: i32 = 36;
pub const POPUP_ROW_HEIGHT_PX: i32 = 32;
pub const POPUP_PADDING_X_PX: i32 = 12;
pub const POPUP_PADDING_Y_PX: i32 = 8;
pub const POPUP_FOOTER_HEIGHT_PX: i32 = 25;
pub const POPUP_MIN_WIDTH_PX: i32 = 304;
pub const POPUP_MAX_WIDTH_PX: i32 = 560;
pub const POPUP_CARET_GAP_PX: i32 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidatePopupLayout {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub selected: usize,
    pub formatted_rows: Vec<String>,
    pub raw_items: Vec<String>,
    pub total_items: usize,
    pub dpi: u32,
    pub active_mode: ForcedModeBadge,
    pub compact_mode_only: bool,
    pub flipped_above_caret: bool,
}

fn clamp_popup_rect(
    caret_rect: ScreenRect,
    work_area: ScreenRect,
    width: i32,
    height: i32,
) -> (i32, i32, bool) {
    let valid_work = work_area.width() > 0 && work_area.height() > 0;
    let mut x = caret_rect.left;
    let mut y = caret_rect.bottom + POPUP_CARET_GAP_PX;
    let mut flipped_above_caret = false;

    if valid_work {
        if y + height > work_area.bottom {
            let above_y = caret_rect.top - height - POPUP_CARET_GAP_PX;
            if above_y >= work_area.top {
                y = above_y;
                flipped_above_caret = true;
            } else {
                y = (work_area.bottom - height).max(work_area.top);
            }
        }
        if y < work_area.top {
            y = work_area.top;
        }
        if x + width > work_area.right {
            x = (work_area.right - width).max(work_area.left);
        }
        if x < work_area.left {
            x = work_area.left;
        }
    }
    (x, y, flipped_above_caret)
}

impl CandidatePopupLayout {
    /// Computes deterministic 96-DPI popup placement relative to `caret_rect`, flipping above the
    /// caret when overflowing `work_area.bottom` and clamping horizontally inside `work_area`.
    pub fn compute(
        caret_rect: ScreenRect,
        work_area: ScreenRect,
        items: &[String],
        selected: usize,
    ) -> Option<Self> {
        Self::compute_with_dpi(caret_rect, work_area, items, selected, BASE_DPI)
    }

    /// Per-Monitor DPI-aware variant of [`Self::compute`].
    pub fn compute_with_dpi(
        caret_rect: ScreenRect,
        work_area: ScreenRect,
        items: &[String],
        selected: usize,
        dpi: u32,
    ) -> Option<Self> {
        if items.is_empty() {
            return None;
        }
        let eff_dpi = if dpi == 0 { BASE_DPI } else { dpi };
        let visible_count = items.len().min(MAX_VISIBLE_CANDIDATES);
        let clamped_selected = selected.min(visible_count - 1);

        let mut max_display_cols = 8usize;
        let mut formatted_rows = Vec::with_capacity(visible_count);
        let mut raw_items = Vec::with_capacity(visible_count);
        for (idx, item) in items.iter().take(visible_count).enumerate() {
            let row = format!("{}. {}", idx + 1, item);
            let cols = display_width_units(item);
            if cols > max_display_cols {
                max_display_cols = cols;
            }
            formatted_rows.push(row);
            raw_items.push(item.clone());
        }

        let logical_text_px = (max_display_cols as i32) * 10 + 36;
        let logical_width = (logical_text_px + POPUP_PADDING_X_PX * 2)
            .clamp(POPUP_MIN_WIDTH_PX, POPUP_MAX_WIDTH_PX);
        let width = scale_px(logical_width, eff_dpi);

        let mode_bar_h = scale_px(POPUP_MODE_BAR_HEIGHT_PX, eff_dpi);
        let row_h = scale_px(POPUP_ROW_HEIGHT_PX, eff_dpi);
        let pad_y = scale_px(POPUP_PADDING_Y_PX, eff_dpi);
        let footer_h = scale_px(POPUP_FOOTER_HEIGHT_PX, eff_dpi);
        let height = mode_bar_h + (visible_count as i32) * row_h + pad_y * 2 + footer_h;

        let (x, y, flipped_above_caret) = clamp_popup_rect(caret_rect, work_area, width, height);

        Some(Self {
            x,
            y,
            width,
            height,
            selected: clamped_selected,
            formatted_rows,
            raw_items,
            total_items: items.len(),
            dpi: eff_dpi,
            active_mode: ForcedModeBadge::Auto,
            compact_mode_only: false,
            flipped_above_caret,
        })
    }

    /// Computes a compact single-row Forced-Mode Pill HUD (`[漢字] [✦ かな] [カナ] [半ｶﾅ] [全英] [半英]`)
    /// displayed below the caret when `F6`..`F10` forced conversion is active during live composition.
    pub fn compute_mode_strip_with_dpi(
        caret_rect: ScreenRect,
        work_area: ScreenRect,
        active_mode: ForcedModeBadge,
        dpi: u32,
    ) -> Self {
        let eff_dpi = if dpi == 0 { BASE_DPI } else { dpi };
        let width = scale_px(POPUP_MIN_WIDTH_PX, eff_dpi);
        let height = scale_px(POPUP_COMPACT_HUD_HEIGHT_PX, eff_dpi);
        let (x, y, flipped_above_caret) = clamp_popup_rect(caret_rect, work_area, width, height);

        Self {
            x,
            y,
            width,
            height,
            selected: 0,
            formatted_rows: Vec::new(),
            raw_items: Vec::new(),
            total_items: 0,
            dpi: eff_dpi,
            active_mode,
            compact_mode_only: true,
            flipped_above_caret,
        }
    }

    pub const fn with_active_mode(mut self, mode: ForcedModeBadge) -> Self {
        self.active_mode = mode;
        self
    }
}

fn display_width_units(s: &str) -> usize {
    s.chars()
        .map(|c| if (c as u32) <= 0x7F { 1 } else { 2 })
        .sum()
}

#[cfg(target_os = "windows")]
pub mod win32_popup {
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    use halfcut_ipc::WireKey;

    use super::{
        CandidatePopupLayout, POPUP_FOOTER_HEIGHT_PX, POPUP_MODE_BAR_HEIGHT_PX, POPUP_PADDING_X_PX,
        POPUP_PADDING_Y_PX, POPUP_ROW_HEIGHT_PX, ScreenRect,
    };
    use crate::translit::ForcedModeBadge;
    use crate::win32_theme::win32_gdi::{
        BOOL, COL_ACCENT_CYAN, COL_BADGE_ACTIVE_BORDER, COL_BADGE_ACTIVE_FILL,
        COL_BADGE_IDLE_BORDER, COL_BADGE_IDLE_FILL, COL_BTN_SECONDARY_HOVER_BORDER,
        COL_BTN_SECONDARY_HOVER_FILL, COL_CARD_BG, COL_CARD_BORDER, COL_DIVIDER,
        COL_ROW_SEL_BORDER, COL_ROW_SEL_FILL, COL_TEXT_BRIGHT, COL_TEXT_MUTED, COL_TEXT_PRIMARY,
        COL_TEXT_SECONDARY, COLORREF, CS_DROPSHADOW, DWORD, HBRUSH, HCURSOR, HDC, HGDIOBJ, HICON,
        HWND, RECT, UINT, apply_win11_popup_chrome, create_cleartype_ui_font, draw_round_pill,
        load_arrow_cursor, load_hand_cursor, paint_double_buffered,
        query_primary_work_area_fallback, to_wide_z,
    };
    use crate::win32_theme::{BASE_DPI, scale_px};

    type HINSTANCE = *mut c_void;
    type ATOM = u16;
    type WPARAM = usize;
    type LPARAM = isize;
    type LRESULT = isize;

    pub type CandidateActionCallback = unsafe fn(*mut c_void, WireKey);

    const WS_POPUP: DWORD = 0x8000_0000;
    const WS_EX_TOPMOST: DWORD = 0x0000_0008;
    const WS_EX_TOOLWINDOW: DWORD = 0x0000_0080;
    const WS_EX_NOACTIVATE: DWORD = 0x0800_0000;

    const SW_HIDE: i32 = 0;
    const HWND_TOPMOST: HWND = (-1isize) as HWND;
    const SWP_NOACTIVATE: UINT = 0x0010;
    const SWP_SHOWWINDOW: UINT = 0x0040;

    const WM_PAINT: UINT = 0x000F;
    const WM_ERASEBKGND: UINT = 0x0014;
    const WM_SETCURSOR: UINT = 0x0020;
    const WM_MOUSEACTIVATE: UINT = 0x0021;
    const WM_MOUSEMOVE: UINT = 0x0200;
    const WM_LBUTTONDOWN: UINT = 0x0201;
    const WM_MOUSELEAVE: UINT = 0x02A3;
    const WM_APP_CAND_ACTION: UINT = 0x8000 + 0x51;

    const MA_NOACTIVATE: LRESULT = 3;
    const HTCLIENT: isize = 1;
    const TME_LEAVE: DWORD = 0x0000_0002;

    const TRANSPARENT: i32 = 1;
    const DT_LEFT: UINT = 0x0000;
    const DT_CENTER: UINT = 0x0001;
    const DT_RIGHT: UINT = 0x0002;
    const DT_VCENTER: UINT = 0x0004;
    const DT_SINGLELINE: UINT = 0x0020;
    const DT_NOPREFIX: UINT = 0x0800;
    const DT_END_ELLIPSIS: UINT = 0x8000;

    const FW_NORMAL: i32 = 400;
    const FW_SEMIBOLD: i32 = 600;

    const GWLP_USERDATA: i32 = -21;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum CandHoverTarget {
        None,
        ModePill(ForcedModeBadge),
        Row(usize),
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
    struct TRACKMOUSEEVENT {
        cb_size: DWORD,
        dw_flags: DWORD,
        hwnd_track: HWND,
        dw_hover_time: DWORD,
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
        fn SetWindowLongPtrW(h_wnd: HWND, n_index: i32, dw_new_long: isize) -> isize;
        fn GetWindowLongPtrW(h_wnd: HWND, n_index: i32) -> isize;
        fn PostMessageW(h_wnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> BOOL;
        fn TrackMouseEvent(lp_event_track: *mut TRACKMOUSEEVENT) -> BOOL;
        fn SetCursor(h_cursor: HCURSOR) -> HCURSOR;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateSolidBrush(color: COLORREF) -> HBRUSH;
        fn DeleteObject(ho: HGDIOBJ) -> BOOL;
        fn SelectObject(hdc: HDC, h: HGDIOBJ) -> HGDIOBJ;
        fn SetBkMode(hdc: HDC, mode: i32) -> i32;
        fn SetTextColor(hdc: HDC, color: COLORREF) -> COLORREF;
    }

    struct PopupPaintState {
        items: Vec<String>,
        total_items: usize,
        selected: usize,
        width: i32,
        height: i32,
        dpi: u32,
        active_mode: ForcedModeBadge,
        compact_mode_only: bool,
        has_dwm_border: bool,
        hover: CandHoverTarget,
        tracking_mouse: bool,
        on_action: Option<CandidateActionCallback>,
        cb_ctx: *mut c_void,
    }

    fn compute_mode_pill_rects(state: &PopupPaintState) -> [(ForcedModeBadge, RECT); 6] {
        let dpi = if state.dpi == 0 { BASE_DPI } else { state.dpi };
        let pad_x = scale_px(8, dpi);
        let gap = scale_px(4, dpi);
        let bar_h = if state.compact_mode_only {
            state.height
        } else {
            scale_px(POPUP_MODE_BAR_HEIGHT_PX, dpi) + scale_px(6, dpi)
        };
        let pill_h = scale_px(22, dpi);
        let top = ((bar_h - pill_h) / 2).max(scale_px(4, dpi));
        let avail_w = (state.width - pad_x * 2 - gap * 5).max(60);
        let pill_w = avail_w / 6;

        let mut out = [(ForcedModeBadge::Auto, RECT::default()); 6];
        for (i, &badge) in ForcedModeBadge::ALL_PILLS.iter().enumerate() {
            let left = pad_x + (i as i32) * (pill_w + gap);
            let right = if i == 5 {
                (state.width - pad_x).max(left + pill_w)
            } else {
                left + pill_w
            };
            out[i] = (
                badge,
                RECT {
                    left,
                    top,
                    right,
                    bottom: top + pill_h,
                },
            );
        }
        out
    }

    fn compute_row_rect(state: &PopupPaintState, idx: usize) -> RECT {
        let dpi = if state.dpi == 0 { BASE_DPI } else { state.dpi };
        let mode_bar_h = scale_px(POPUP_MODE_BAR_HEIGHT_PX, dpi);
        let pad_y = scale_px(POPUP_PADDING_Y_PX, dpi);
        let row_h = scale_px(POPUP_ROW_HEIGHT_PX, dpi);
        let pill_inset_x = scale_px(6, dpi);
        let row_top = mode_bar_h + pad_y + (idx as i32) * row_h;
        RECT {
            left: pill_inset_x,
            top: row_top + scale_px(1, dpi),
            right: state.width - pill_inset_x,
            bottom: row_top + row_h - scale_px(1, dpi),
        }
    }

    fn hit_test_candidate_popup(state: &PopupPaintState, x: i32, y: i32) -> CandHoverTarget {
        for (badge, rc) in compute_mode_pill_rects(state) {
            if rc.contains(x, y) {
                return CandHoverTarget::ModePill(badge);
            }
        }
        if !state.compact_mode_only {
            for idx in 0..state.items.len() {
                if compute_row_rect(state, idx).contains(x, y) {
                    return CandHoverTarget::Row(idx);
                }
            }
        }
        CandHoverTarget::None
    }

    fn encode_action_wparam(target: CandHoverTarget) -> Option<WPARAM> {
        match target {
            CandHoverTarget::None => None,
            CandHoverTarget::ModePill(ForcedModeBadge::Auto) => Some(1),
            CandHoverTarget::ModePill(ForcedModeBadge::Hiragana) => Some(2),
            CandHoverTarget::ModePill(ForcedModeBadge::Katakana) => Some(3),
            CandHoverTarget::ModePill(ForcedModeBadge::HalfKatakana) => Some(4),
            CandHoverTarget::ModePill(ForcedModeBadge::FullAscii) => Some(5),
            CandHoverTarget::ModePill(ForcedModeBadge::HalfAscii) => Some(6),
            CandHoverTarget::Row(idx) if idx < 9 => Some(100 + idx),
            CandHoverTarget::Row(_) => None,
        }
    }

    fn decode_action_wparam(code: WPARAM) -> Option<WireKey> {
        match code {
            1 => Some(WireKey::ForceJapanese),
            2 => Some(WireKey::F6),
            3 => Some(WireKey::F7),
            4 => Some(WireKey::F8),
            5 => Some(WireKey::F9),
            6 => Some(WireKey::F10),
            100..=108 => Some(WireKey::Select((code - 100) as u8)),
            _ => None,
        }
    }

    static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

    fn class_name_wide() -> &'static [u16] {
        static NAME: OnceLock<Vec<u16>> = OnceLock::new();
        NAME.get_or_init(|| {
            to_wide_z(concat!(
                "HalfcutCandidatePopupWindow_",
                env!("CARGO_PKG_VERSION")
            ))
        })
    }

    fn ensure_class_registered(hinst: HINSTANCE) {
        if CLASS_REGISTERED.load(Ordering::Acquire) {
            return;
        }
        let wc = WNDCLASSEXW {
            cb_size: std::mem::size_of::<WNDCLASSEXW>() as UINT,
            style: CS_DROPSHADOW,
            lpfn_wnd_proc: popup_wnd_proc,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: ptr::null_mut(),
            h_cursor: load_arrow_cursor(),
            hbr_background: ptr::null_mut(),
            lpsz_menu_name: ptr::null(),
            lpsz_class_name: class_name_wide().as_ptr(),
            h_icon_sm: ptr::null_mut(),
        };
        let atom = unsafe { RegisterClassExW(&wc) };
        if atom != 0 {
            CLASS_REGISTERED.store(true, Ordering::Release);
        }
    }

    unsafe extern "system" fn popup_wnd_proc(
        hwnd: HWND,
        msg: UINT,
        w_param: WPARAM,
        l_param: LPARAM,
    ) -> LRESULT {
        let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PopupPaintState };

        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE,
            WM_ERASEBKGND => 1,
            WM_SETCURSOR => {
                if !state_ptr.is_null() && (lparam_loword(l_param) as isize) == HTCLIENT {
                    let st = unsafe { &*state_ptr };
                    let cur = if st.hover != CandHoverTarget::None {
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
                unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) }
            }
            WM_MOUSEMOVE => {
                if !state_ptr.is_null() {
                    let st = unsafe { &mut *state_ptr };
                    let x = (l_param as i16) as i32;
                    let y = ((l_param >> 16) as i16) as i32;
                    let next_hover = hit_test_candidate_popup(st, x, y);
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
                    if st.hover != CandHoverTarget::None {
                        st.hover = CandHoverTarget::None;
                        unsafe {
                            let _ = InvalidateRect(hwnd, ptr::null(), 0);
                        }
                    }
                }
                0
            }
            WM_LBUTTONDOWN => {
                if !state_ptr.is_null() {
                    let st = unsafe { &*state_ptr };
                    let x = (l_param as i16) as i32;
                    let y = ((l_param >> 16) as i16) as i32;
                    let hit = hit_test_candidate_popup(st, x, y);
                    if let Some(code) = encode_action_wparam(hit) {
                        unsafe {
                            let _ = PostMessageW(hwnd, WM_APP_CAND_ACTION, code, 0);
                        }
                    }
                }
                0
            }
            WM_APP_CAND_ACTION => {
                if !state_ptr.is_null() {
                    let st = unsafe { &*state_ptr };
                    if let (Some(cb), Some(key)) = (st.on_action, decode_action_wparam(w_param)) {
                        unsafe {
                            cb(st.cb_ctx, key);
                        }
                    }
                }
                0
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT {
                    hdc: ptr::null_mut(),
                    f_erase: 0,
                    rc_paint: RECT::default(),
                    f_restore: 0,
                    f_inc_update: 0,
                    rgb_reserved: [0; 32],
                };
                let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
                if !hdc.is_null() {
                    if !state_ptr.is_null() {
                        let st = unsafe { &*state_ptr };
                        paint_double_buffered(hdc, st.width, st.height, |mem_dc| {
                            paint_popup_frame(mem_dc, st);
                        });
                    }
                    unsafe {
                        let _ = EndPaint(hwnd, &ps);
                    }
                }
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) },
        }
    }

    #[inline]
    const fn lparam_loword(lp: LPARAM) -> u16 {
        (lp & 0xFFFF) as u16
    }

    fn paint_popup_frame(hdc: HDC, state: &PopupPaintState) {
        let dpi = if state.dpi == 0 { BASE_DPI } else { state.dpi };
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

        let pad_x = scale_px(POPUP_PADDING_X_PX, dpi);
        let pad_y = scale_px(POPUP_PADDING_Y_PX, dpi);
        let mode_bar_h = scale_px(POPUP_MODE_BAR_HEIGHT_PX, dpi);
        let row_h = scale_px(POPUP_ROW_HEIGHT_PX, dpi);
        let footer_h = scale_px(POPUP_FOOTER_HEIGHT_PX, dpi);
        let pill_radius = scale_px(6, dpi);
        let mode_pill_radius = scale_px(5, dpi);
        let badge_size = scale_px(20, dpi);
        let badge_radius = scale_px(5, dpi);

        let font_cand_norm = create_cleartype_ui_font(scale_px(-16, dpi), FW_NORMAL);
        let font_cand_sel = create_cleartype_ui_font(scale_px(-16, dpi), FW_SEMIBOLD);
        let font_badge = create_cleartype_ui_font(scale_px(-12, dpi), FW_SEMIBOLD);
        let font_mode_pill = create_cleartype_ui_font(scale_px(-11, dpi), FW_SEMIBOLD);
        let font_footer = create_cleartype_ui_font(scale_px(-11, dpi), FW_NORMAL);
        let font_counter = create_cleartype_ui_font(scale_px(-11, dpi), FW_SEMIBOLD);

        let old_font = if !font_mode_pill.is_null() {
            unsafe { SelectObject(hdc, font_mode_pill as HGDIOBJ) }
        } else {
            ptr::null_mut()
        };

        // 1. Top Forced-Mode Quick-Switch Pill Bar (`[漢字] [かな] [カナ] [半ｶﾅ] [全英] [半英]`)
        for (badge, rc) in compute_mode_pill_rects(state) {
            let is_active = state.active_mode == badge;
            let is_hovered = state.hover == CandHoverTarget::ModePill(badge);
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
            draw_round_pill(hdc, rc, mode_pill_radius, fill, border, 1);

            let mut label_rc = rc;
            let label = badge.pill_label(is_active);
            let label_wide: Vec<u16> = label.encode_utf16().collect();
            unsafe {
                if !font_mode_pill.is_null() {
                    let _ = SelectObject(hdc, font_mode_pill as HGDIOBJ);
                }
                SetTextColor(hdc, text_col);
                let _ = DrawTextW(
                    hdc,
                    label_wide.as_ptr(),
                    label_wide.len() as i32,
                    &mut label_rc,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            }
        }

        // Compact single-row Forced-Mode HUD stops here cleanly!
        if state.compact_mode_only {
            unsafe {
                if !old_font.is_null() {
                    let _ = SelectObject(hdc, old_font);
                }
                for f in [
                    font_counter,
                    font_footer,
                    font_mode_pill,
                    font_badge,
                    font_cand_sel,
                    font_cand_norm,
                ] {
                    if !f.is_null() {
                        let _ = DeleteObject(f as HGDIOBJ);
                    }
                }
            }
            return;
        }

        let top_div_rc = RECT {
            left: pad_x,
            top: mode_bar_h + scale_px(3, dpi),
            right: state.width - pad_x,
            bottom: mode_bar_h + scale_px(3, dpi) + 1,
        };
        let divider_brush = unsafe { CreateSolidBrush(COL_DIVIDER) };
        unsafe {
            FillRect(hdc, &top_div_rc, divider_brush);
        }

        let accent_brush = unsafe { CreateSolidBrush(COL_ACCENT_CYAN) };

        // 2. Candidate rows (`1`..`9`)
        for (idx, item_text) in state.items.iter().enumerate() {
            let row_top = mode_bar_h + pad_y + (idx as i32) * row_h;
            let row_bottom = row_top + row_h;
            let is_sel = idx == state.selected;
            let is_hovered = state.hover == CandHoverTarget::Row(idx);
            let hi_rc = compute_row_rect(state, idx);

            if is_sel {
                draw_round_pill(
                    hdc,
                    hi_rc,
                    pill_radius,
                    COL_ROW_SEL_FILL,
                    COL_ROW_SEL_BORDER,
                    1,
                );

                // WinUI 3 vertical left accent bar
                let bar_h = scale_px(16, dpi);
                let bar_w = scale_px(3, dpi);
                let bar_top = row_top + (row_h - bar_h) / 2;
                let bar_rc = RECT {
                    left: hi_rc.left + scale_px(3, dpi),
                    top: bar_top,
                    right: hi_rc.left + scale_px(3, dpi) + bar_w,
                    bottom: bar_top + bar_h,
                };
                unsafe {
                    FillRect(hdc, &bar_rc, accent_brush);
                }
            } else if is_hovered {
                draw_round_pill(
                    hdc,
                    hi_rc,
                    pill_radius,
                    COL_BADGE_IDLE_FILL,
                    COL_BADGE_IDLE_BORDER,
                    1,
                );
            }

            // Keycap index badge (`1`..`9`)
            let badge_left = pad_x + scale_px(4, dpi);
            let badge_top = row_top + (row_h - badge_size) / 2;
            let mut badge_rc = RECT {
                left: badge_left,
                top: badge_top,
                right: badge_left + badge_size,
                bottom: badge_top + badge_size,
            };
            if is_sel {
                draw_round_pill(
                    hdc,
                    badge_rc,
                    badge_radius,
                    COL_BADGE_ACTIVE_FILL,
                    COL_BADGE_ACTIVE_BORDER,
                    1,
                );
            } else {
                draw_round_pill(
                    hdc,
                    badge_rc,
                    badge_radius,
                    COL_BADGE_IDLE_FILL,
                    COL_BADGE_IDLE_BORDER,
                    1,
                );
            }

            let digit_str = format!("{}", idx + 1);
            let digit_wide: Vec<u16> = digit_str.encode_utf16().collect();
            unsafe {
                if !font_badge.is_null() {
                    let _ = SelectObject(hdc, font_badge as HGDIOBJ);
                }
                SetTextColor(
                    hdc,
                    if is_sel {
                        COL_ACCENT_CYAN
                    } else {
                        COL_TEXT_SECONDARY
                    },
                );
                let _ = DrawTextW(
                    hdc,
                    digit_wide.as_ptr(),
                    digit_wide.len() as i32,
                    &mut badge_rc,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            }

            // Candidate surface text
            let mut text_rc = RECT {
                left: badge_rc.right + scale_px(10, dpi),
                top: row_top,
                right: state.width - pad_x,
                bottom: row_bottom,
            };
            let item_wide: Vec<u16> = item_text.encode_utf16().collect();
            unsafe {
                let target_font = if is_sel {
                    font_cand_sel
                } else {
                    font_cand_norm
                };
                if !target_font.is_null() {
                    let _ = SelectObject(hdc, target_font as HGDIOBJ);
                }
                SetTextColor(
                    hdc,
                    if is_sel || is_hovered {
                        COL_TEXT_BRIGHT
                    } else {
                        COL_TEXT_PRIMARY
                    },
                );
                let _ = DrawTextW(
                    hdc,
                    item_wide.as_ptr(),
                    item_wide.len() as i32,
                    &mut text_rc,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
            }
        }

        // 3. Footer status strip (`F6〜F10 かな/英数 · Ctrl×2 訂正` + `1 / N`)
        let footer_top = (state.height - footer_h).max(0);
        let divider_rc = RECT {
            left: pad_x,
            top: footer_top,
            right: state.width - pad_x,
            bottom: footer_top + 1,
        };
        unsafe {
            FillRect(hdc, &divider_rc, divider_brush);
            let _ = DeleteObject(divider_brush as HGDIOBJ);
        }

        let total = state.total_items.max(state.items.len()).max(1);
        let counter_str = format!("{} / {}", (state.selected + 1).min(total), total);
        let counter_wide: Vec<u16> = counter_str.encode_utf16().collect();
        let counter_w = scale_px(52, dpi);
        let mut counter_rc = RECT {
            left: (state.width - pad_x - counter_w).max(pad_x),
            top: footer_top + 1,
            right: state.width - pad_x,
            bottom: state.height - scale_px(2, dpi),
        };
        unsafe {
            if !font_counter.is_null() {
                let _ = SelectObject(hdc, font_counter as HGDIOBJ);
            }
            SetTextColor(hdc, COL_TEXT_SECONDARY);
            let _ = DrawTextW(
                hdc,
                counter_wide.as_ptr(),
                counter_wide.len() as i32,
                &mut counter_rc,
                DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }

        let hint_str = "F6〜F10 かな/英数 · Ctrl×2 訂正";
        let hint_wide: Vec<u16> = hint_str.encode_utf16().collect();
        let mut hint_rc = RECT {
            left: pad_x,
            top: footer_top + 1,
            right: (counter_rc.left - scale_px(6, dpi)).max(pad_x),
            bottom: state.height - scale_px(2, dpi),
        };
        unsafe {
            if !font_footer.is_null() {
                let _ = SelectObject(hdc, font_footer as HGDIOBJ);
            }
            SetTextColor(hdc, COL_TEXT_MUTED);
            let _ = DrawTextW(
                hdc,
                hint_wide.as_ptr(),
                hint_wide.len() as i32,
                &mut hint_rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        }

        unsafe {
            if !old_font.is_null() {
                let _ = SelectObject(hdc, old_font);
            }
            for f in [
                font_counter,
                font_footer,
                font_mode_pill,
                font_badge,
                font_cand_sel,
                font_cand_norm,
            ] {
                if !f.is_null() {
                    let _ = DeleteObject(f as HGDIOBJ);
                }
            }
            let _ = DeleteObject(accent_brush as HGDIOBJ);
        }
    }

    pub fn query_primary_work_area() -> ScreenRect {
        query_primary_work_area_fallback()
    }

    pub struct Win32CandidateWindow {
        hwnd: HWND,
        paint_state: Box<PopupPaintState>,
    }

    impl Win32CandidateWindow {
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        pub fn new(hinst: HINSTANCE) -> Self {
            Self::with_action_callback(hinst, None, ptr::null_mut())
        }

        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        pub fn with_action_callback(
            hinst: HINSTANCE,
            on_action: Option<CandidateActionCallback>,
            cb_ctx: *mut c_void,
        ) -> Self {
            ensure_class_registered(hinst);
            let mut paint_state = Box::new(PopupPaintState {
                items: Vec::new(),
                total_items: 0,
                selected: 0,
                width: 304,
                height: 80,
                dpi: BASE_DPI,
                active_mode: ForcedModeBadge::Auto,
                compact_mode_only: false,
                has_dwm_border: false,
                hover: CandHoverTarget::None,
                tracking_mouse: false,
                on_action,
                cb_ctx,
            });
            let empty_title = [0u16; 1];
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    class_name_wide().as_ptr(),
                    empty_title.as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    304,
                    80,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    hinst,
                    ptr::null_mut(),
                )
            };
            if !hwnd.is_null() {
                paint_state.has_dwm_border = apply_win11_popup_chrome(hwnd, COL_CARD_BORDER);
                let state_ptr = (&mut *paint_state as *mut PopupPaintState) as isize;
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr);
                }
            }
            Self { hwnd, paint_state }
        }

        pub fn show_layout(&mut self, layout: &CandidatePopupLayout) {
            if self.hwnd.is_null() {
                return;
            }
            self.paint_state.hover = CandHoverTarget::None;
            self.paint_state.active_mode = layout.active_mode;
            self.paint_state.compact_mode_only = layout.compact_mode_only;
            if layout.compact_mode_only {
                self.paint_state.items.clear();
                self.paint_state.total_items = 0;
            } else if !layout.raw_items.is_empty() {
                self.paint_state.items.clone_from(&layout.raw_items);
                self.paint_state.total_items = layout.total_items.max(self.paint_state.items.len());
            } else {
                self.paint_state.items = layout
                    .formatted_rows
                    .iter()
                    .map(|r| {
                        r.split_once(". ")
                            .map(|(_, rest)| rest.to_owned())
                            .unwrap_or_else(|| r.clone())
                    })
                    .collect();
                self.paint_state.total_items = layout.total_items.max(self.paint_state.items.len());
            }
            self.paint_state.selected = layout.selected;
            self.paint_state.width = layout.width;
            self.paint_state.height = layout.height;
            self.paint_state.dpi = if layout.dpi == 0 {
                BASE_DPI
            } else {
                layout.dpi
            };
            let state_ptr = (&mut *self.paint_state as *mut PopupPaintState) as isize;
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, state_ptr);
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    layout.x,
                    layout.y,
                    layout.width,
                    layout.height,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                InvalidateRect(self.hwnd, ptr::null(), 0);
            }
        }

        pub fn hide(&mut self) {
            self.paint_state.hover = CandHoverTarget::None;
            if !self.hwnd.is_null() {
                unsafe {
                    ShowWindow(self.hwnd, SW_HIDE);
                }
            }
        }
    }

    impl Drop for Win32CandidateWindow {
        fn drop(&mut self) {
            self.paint_state.on_action = None;
            if !self.hwnd.is_null() {
                unsafe {
                    SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                    DestroyWindow(self.hwnd);
                }
                self.hwnd = ptr::null_mut();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_popup_layout_scales_dimensions_with_dpi_and_tracks_total_items() {
        let work = ScreenRect::new(0, 0, 3840, 2100);
        let caret = ScreenRect::new(500, 400, 504, 436);
        let items: Vec<String> = (1..=12).map(|i| format!("候補{i}")).collect();

        let base = CandidatePopupLayout::compute(caret, work, &items, 2)
            .expect("96 dpi")
            .with_active_mode(ForcedModeBadge::Hiragana);
        let hi =
            CandidatePopupLayout::compute_with_dpi(caret, work, &items, 2, 144).expect("144 dpi");
        let strip = CandidatePopupLayout::compute_mode_strip_with_dpi(
            caret,
            work,
            ForcedModeBadge::Hiragana,
            144,
        );

        assert_eq!(base.raw_items.len(), MAX_VISIBLE_CANDIDATES);
        assert_eq!(base.total_items, 12);
        assert_eq!(base.active_mode, ForcedModeBadge::Hiragana);
        assert!(!base.compact_mode_only);
        assert_eq!(base.raw_items[0], "候補1");
        assert_eq!(base.formatted_rows[0], "1. 候補1");
        assert_eq!(hi.y, caret.bottom + POPUP_CARET_GAP_PX);
        assert!(hi.width > base.width);
        assert!(hi.height > base.height);
        assert!(strip.compact_mode_only);
        assert_eq!(strip.active_mode, ForcedModeBadge::Hiragana);
        assert!(strip.height < hi.height);
    }
}
