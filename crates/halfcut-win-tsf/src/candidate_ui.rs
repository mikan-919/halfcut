//! Platform-independent candidate popup layout geometry + native Win32 non-activating
//! top-most GDI popup window (`WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`).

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
pub const POPUP_ROW_HEIGHT_PX: i32 = 28;
pub const POPUP_PADDING_X_PX: i32 = 12;
pub const POPUP_PADDING_Y_PX: i32 = 6;
pub const POPUP_MIN_WIDTH_PX: i32 = 180;
pub const POPUP_MAX_WIDTH_PX: i32 = 520;
pub const POPUP_CARET_GAP_PX: i32 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidatePopupLayout {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub selected: usize,
    pub formatted_rows: Vec<String>,
    pub flipped_above_caret: bool,
}

impl CandidatePopupLayout {
    /// Computes deterministic popup placement relative to `caret_rect`, flipping above the caret
    /// when overflowing `work_area.bottom` and clamping horizontally inside `work_area`.
    pub fn compute(
        caret_rect: ScreenRect,
        work_area: ScreenRect,
        items: &[String],
        selected: usize,
    ) -> Option<Self> {
        if items.is_empty() {
            return None;
        }
        let visible_count = items.len().min(MAX_VISIBLE_CANDIDATES);
        let clamped_selected = selected.min(visible_count - 1);

        let mut max_display_cols = 8usize;
        let mut formatted_rows = Vec::with_capacity(visible_count);
        for (idx, item) in items.iter().take(visible_count).enumerate() {
            let row = format!("{}. {}", idx + 1, item);
            let cols = display_width_units(&row);
            if cols > max_display_cols {
                max_display_cols = cols;
            }
            formatted_rows.push(row);
        }

        let estimated_text_px = (max_display_cols as i32) * 10;
        let width = (estimated_text_px + POPUP_PADDING_X_PX * 2)
            .clamp(POPUP_MIN_WIDTH_PX, POPUP_MAX_WIDTH_PX);
        let height = (visible_count as i32) * POPUP_ROW_HEIGHT_PX + POPUP_PADDING_Y_PX * 2;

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

        Some(Self {
            x,
            y,
            width,
            height,
            selected: clamped_selected,
            formatted_rows,
            flipped_above_caret,
        })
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

    use super::{
        CandidatePopupLayout, POPUP_PADDING_X_PX, POPUP_PADDING_Y_PX, POPUP_ROW_HEIGHT_PX,
        ScreenRect,
    };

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
    type BOOL = i32;
    type WPARAM = usize;
    type LPARAM = isize;
    type LRESULT = isize;
    type COLORREF = u32;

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
    const WM_MOUSEACTIVATE: UINT = 0x0021;
    const MA_NOACTIVATE: LRESULT = 3;

    const SPI_GETWORKAREA: UINT = 0x0030;
    const TRANSPARENT: i32 = 1;
    const DT_LEFT: UINT = 0x0000;
    const DT_VCENTER: UINT = 0x0004;
    const DT_SINGLELINE: UINT = 0x0020;
    const DT_NOPREFIX: UINT = 0x0800;

    const FW_NORMAL: i32 = 400;
    const DEFAULT_CHARSET: DWORD = 1;
    const OUT_DEFAULT_PRECIS: DWORD = 0;
    const CLIP_DEFAULT_PRECIS: DWORD = 0;
    const CLEARTYPE_QUALITY: DWORD = 5;
    const DEFAULT_PITCH: DWORD = 0;

    const GWLP_USERDATA: i32 = -21;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct RECT {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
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
        fn SystemParametersInfoW(
            ui_action: UINT,
            ui_param: UINT,
            pv_param: *mut c_void,
            f_win_ini: UINT,
        ) -> BOOL;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateSolidBrush(color: COLORREF) -> HBRUSH;
        fn DeleteObject(ho: HGDIOBJ) -> BOOL;
        fn SelectObject(hdc: HDC, h: HGDIOBJ) -> HGDIOBJ;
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
    }

    const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
        (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
    }

    struct PopupPaintState {
        rows: Vec<String>,
        selected: usize,
        width: i32,
        height: i32,
    }

    static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

    fn class_name_wide() -> &'static [u16] {
        static NAME: OnceLock<Vec<u16>> = OnceLock::new();
        NAME.get_or_init(|| {
            "HalfcutCandidatePopupWindow"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect()
        })
    }

    fn ensure_class_registered(hinst: HINSTANCE) {
        if CLASS_REGISTERED.load(Ordering::Acquire) {
            return;
        }
        let wc = WNDCLASSEXW {
            cb_size: std::mem::size_of::<WNDCLASSEXW>() as UINT,
            style: 0,
            lpfn_wnd_proc: popup_wnd_proc,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: ptr::null_mut(),
            h_cursor: ptr::null_mut(),
            hbr_background: ptr::null_mut(),
            lpsz_menu_name: ptr::null(),
            lpsz_class_name: class_name_wide().as_ptr(),
            h_icon_sm: ptr::null_mut(),
        };
        unsafe {
            let _ = RegisterClassExW(&wc);
        }
        CLASS_REGISTERED.store(true, Ordering::Release);
    }

    unsafe extern "system" fn popup_wnd_proc(
        hwnd: HWND,
        msg: UINT,
        w_param: WPARAM,
        l_param: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE,
            WM_ERASEBKGND => 1,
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
                    let state_ptr =
                        unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const PopupPaintState };
                    unsafe { paint_popup(hdc, state_ptr) };
                    unsafe {
                        EndPaint(hwnd, &ps);
                    }
                }
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) },
        }
    }

    unsafe fn paint_popup(hdc: HDC, state_ptr: *const PopupPaintState) {
        if state_ptr.is_null() {
            return;
        }
        let state = unsafe { &*state_ptr };
        let full_rc = RECT {
            left: 0,
            top: 0,
            right: state.width,
            bottom: state.height,
        };

        let bg_brush = unsafe { CreateSolidBrush(rgb(0x1E, 0x22, 0x2A)) };
        let border_brush = unsafe { CreateSolidBrush(rgb(0x3A, 0x42, 0x52)) };
        let sel_brush = unsafe { CreateSolidBrush(rgb(0x2E, 0x5B, 0x9E)) };

        unsafe {
            FillRect(hdc, &full_rc, bg_brush);
            FrameRect(hdc, &full_rc, border_brush);
            SetBkMode(hdc, TRANSPARENT);
        }

        let face: Vec<u16> = "Yu Gothic UI"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let font = unsafe {
            CreateFontW(
                -16,
                0,
                0,
                0,
                FW_NORMAL,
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
        };
        let old_font = if !font.is_null() {
            unsafe { SelectObject(hdc, font as HGDIOBJ) }
        } else {
            ptr::null_mut()
        };

        for (idx, row_text) in state.rows.iter().enumerate() {
            let row_top = POPUP_PADDING_Y_PX + (idx as i32) * POPUP_ROW_HEIGHT_PX;
            let row_bottom = row_top + POPUP_ROW_HEIGHT_PX;
            if idx == state.selected {
                let hi_rc = RECT {
                    left: 2,
                    top: row_top,
                    right: state.width - 2,
                    bottom: row_bottom,
                };
                unsafe {
                    FillRect(hdc, &hi_rc, sel_brush);
                    SetTextColor(hdc, rgb(0xFF, 0xFF, 0xFF));
                }
            } else {
                unsafe {
                    SetTextColor(hdc, rgb(0xE6, 0xEC, 0xF5));
                }
            }

            let mut text_rc = RECT {
                left: POPUP_PADDING_X_PX,
                top: row_top,
                right: state.width - POPUP_PADDING_X_PX,
                bottom: row_bottom,
            };
            let wide: Vec<u16> = row_text.encode_utf16().collect();
            unsafe {
                DrawTextW(
                    hdc,
                    wide.as_ptr(),
                    wide.len() as i32,
                    &mut text_rc,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            }
        }

        if !old_font.is_null() {
            unsafe {
                SelectObject(hdc, old_font);
            }
        }
        if !font.is_null() {
            unsafe {
                DeleteObject(font as HGDIOBJ);
            }
        }
        unsafe {
            DeleteObject(sel_brush as HGDIOBJ);
            DeleteObject(border_brush as HGDIOBJ);
            DeleteObject(bg_brush as HGDIOBJ);
        }
    }

    pub fn query_primary_work_area() -> ScreenRect {
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let ok = unsafe {
            SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut rc as *mut RECT) as *mut c_void, 0)
        };
        if ok != 0 && rc.right > rc.left && rc.bottom > rc.top {
            ScreenRect::new(rc.left, rc.top, rc.right, rc.bottom)
        } else {
            ScreenRect::new(0, 0, 1920, 1080)
        }
    }

    pub struct Win32CandidateWindow {
        hwnd: HWND,
        paint_state: Box<PopupPaintState>,
    }

    impl Win32CandidateWindow {
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        pub fn new(hinst: HINSTANCE) -> Self {
            ensure_class_registered(hinst);
            let paint_state = Box::new(PopupPaintState {
                rows: Vec::new(),
                selected: 0,
                width: 220,
                height: 60,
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
                    220,
                    60,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    hinst,
                    ptr::null_mut(),
                )
            };
            let win = Self { hwnd, paint_state };
            if !win.hwnd.is_null() {
                let state_ptr = (&*win.paint_state as *const PopupPaintState) as isize;
                unsafe {
                    SetWindowLongPtrW(win.hwnd, GWLP_USERDATA, state_ptr);
                }
            }
            win
        }

        pub fn show_layout(&mut self, layout: &CandidatePopupLayout) {
            if self.hwnd.is_null() {
                return;
            }
            self.paint_state.rows.clone_from(&layout.formatted_rows);
            self.paint_state.selected = layout.selected;
            self.paint_state.width = layout.width;
            self.paint_state.height = layout.height;
            let state_ptr = (&*self.paint_state as *const PopupPaintState) as isize;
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
                InvalidateRect(self.hwnd, ptr::null(), 1);
            }
        }

        pub fn hide(&mut self) {
            if !self.hwnd.is_null() {
                unsafe {
                    ShowWindow(self.hwnd, SW_HIDE);
                }
            }
        }
    }

    impl Drop for Win32CandidateWindow {
        fn drop(&mut self) {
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
