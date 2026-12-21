//! Zero-dependency Windows 11 Fluent Obsidian theme primitives: Per-Monitor High-DPI scaling,
//! multi-monitor work-area discovery, dynamic `dwmapi.dll` hardware rounded corners & borders,
//! and flicker-free offscreen double-buffered GDI rendering.

/// Standard Win32 100% logical DPI baseline.
pub const BASE_DPI: u32 = 96;

/// Scales a 96-DPI logical pixel dimension (including negative GDI font heights) symmetrically
/// to `dpi` with nearest-integer rounding.
pub const fn scale_px(px: i32, dpi: u32) -> i32 {
    if dpi == 0 || dpi == BASE_DPI || px == 0 {
        return px;
    }
    let d = dpi as i64;
    let base = BASE_DPI as i64;
    if px > 0 {
        (((px as i64) * d + (base / 2)) / base) as i32
    } else {
        -((((-px) as i64) * d + (base / 2)) / base) as i32
    }
}

#[cfg(target_os = "windows")]
pub mod win32_gdi {
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::OnceLock;

    use super::BASE_DPI;
    use crate::candidate_ui::ScreenRect;

    pub type HWND = *mut c_void;
    pub type HDC = *mut c_void;
    pub type HBRUSH = *mut c_void;
    pub type HPEN = *mut c_void;
    pub type HFONT = *mut c_void;
    pub type HBITMAP = *mut c_void;
    pub type HGDIOBJ = *mut c_void;
    pub type HMODULE = *mut c_void;
    pub type HMONITOR = *mut c_void;
    pub type HCURSOR = *mut c_void;
    pub type HICON = *mut c_void;
    pub type COLORREF = u32;
    pub type BOOL = i32;
    pub type UINT = u32;
    pub type DWORD = u32;
    pub type HRESULT = i32;

    pub const CS_DROPSHADOW: UINT = 0x0002_0000;

    const SPI_GETWORKAREA: UINT = 0x0030;
    const MONITOR_DEFAULTTONEAREST: DWORD = 0x0000_0002;
    const MDT_EFFECTIVE_DPI: i32 = 0;
    const LOGPIXELSX: i32 = 88;
    const SRCCOPY: DWORD = 0x00CC_0020;
    const PS_SOLID: i32 = 0;

    const DEFAULT_CHARSET: DWORD = 1;
    const OUT_DEFAULT_PRECIS: DWORD = 0;
    const CLIP_DEFAULT_PRECIS: DWORD = 0;
    const CLEARTYPE_QUALITY: DWORD = 5;
    const DEFAULT_PITCH: DWORD = 0;

    const IDC_ARROW_RES: *const u16 = 32512usize as *const u16;
    const IDC_HAND_RES: *const u16 = 32649usize as *const u16;

    const DWMWA_USE_IMMERSIVE_DARK_MODE: DWORD = 20;
    const DWMWA_WINDOW_CORNER_PREFERENCE: DWORD = 33;
    const DWMWA_BORDER_COLOR: DWORD = 34;
    const DWMWCP_ROUND: DWORD = 2;

    // Shared Halfcut Fluent Obsidian Dark Palette
    pub const COL_CARD_BG: COLORREF = rgb(0x12, 0x17, 0x22);
    pub const COL_CARD_BORDER: COLORREF = rgb(0x2A, 0x3B, 0x52);
    pub const COL_DIVIDER: COLORREF = rgb(0x1E, 0x29, 0x3B);
    pub const COL_WELL_GLOW_FILL: COLORREF = rgb(0x15, 0x26, 0x3B);
    pub const COL_WELL_GLOW_BORDER: COLORREF = rgb(0x1F, 0x3B, 0x5C);
    pub const COL_WELL_BG: COLORREF = rgb(0x09, 0x0D, 0x14);
    pub const COL_ACCENT_CYAN: COLORREF = rgb(0x38, 0xBD, 0xF8);
    pub const COL_ROW_SEL_FILL: COLORREF = rgb(0x1E, 0x2D, 0x42);
    pub const COL_ROW_SEL_BORDER: COLORREF = rgb(0x2E, 0x4A, 0x6E);
    pub const COL_BADGE_ACTIVE_FILL: COLORREF = rgb(0x0E, 0x2A, 0x42);
    pub const COL_BADGE_ACTIVE_BORDER: COLORREF = rgb(0x1E, 0x4E, 0x79);
    pub const COL_BADGE_IDLE_FILL: COLORREF = rgb(0x1A, 0x22, 0x32);
    pub const COL_BADGE_IDLE_BORDER: COLORREF = rgb(0x28, 0x35, 0x48);
    pub const COL_BTN_PRIMARY_FILL: COLORREF = rgb(0x03, 0x69, 0xA1);
    pub const COL_BTN_PRIMARY_BORDER: COLORREF = rgb(0x02, 0x84, 0xC7);
    pub const COL_BTN_PRIMARY_HOVER_FILL: COLORREF = rgb(0x02, 0x84, 0xC7);
    pub const COL_BTN_SECONDARY_FILL: COLORREF = rgb(0x1A, 0x22, 0x32);
    pub const COL_BTN_SECONDARY_BORDER: COLORREF = rgb(0x2B, 0x38, 0x4E);
    pub const COL_BTN_SECONDARY_HOVER_FILL: COLORREF = rgb(0x25, 0x31, 0x47);
    pub const COL_BTN_SECONDARY_HOVER_BORDER: COLORREF = rgb(0x3E, 0x51, 0x70);
    pub const COL_TEXT_BRIGHT: COLORREF = rgb(0xF8, 0xFA, 0xFC);
    pub const COL_TEXT_PRIMARY: COLORREF = rgb(0xCB, 0xD5, 0xE1);
    pub const COL_TEXT_SECONDARY: COLORREF = rgb(0x94, 0xA3, 0xB8);
    pub const COL_TEXT_MUTED: COLORREF = rgb(0x64, 0x74, 0x8B);

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct RECT {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
    }

    impl RECT {
        pub const fn contains(&self, x: i32, y: i32) -> bool {
            x >= self.left && x < self.right && y >= self.top && y < self.bottom
        }
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct POINT {
        pub x: i32,
        pub y: i32,
    }

    #[repr(C)]
    struct MONITORINFO {
        cb_size: DWORD,
        rc_monitor: RECT,
        rc_work: RECT,
        dw_flags: DWORD,
    }

    type DwmSetWindowAttributeFn =
        unsafe extern "system" fn(HWND, DWORD, *const c_void, DWORD) -> HRESULT;
    type GetDpiForMonitorFn =
        unsafe extern "system" fn(HMONITOR, i32, *mut UINT, *mut UINT) -> HRESULT;
    type GetDpiForWindowFn = unsafe extern "system" fn(HWND) -> UINT;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(lp_lib_file_name: *const u16) -> HMODULE;
        fn GetModuleHandleW(lp_module_name: *const u16) -> HMODULE;
        fn GetProcAddress(h_module: HMODULE, lp_proc_name: *const u8) -> *const c_void;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn LoadCursorW(h_instance: HMODULE, lp_cursor_name: *const u16) -> HCURSOR;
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
        fn DeleteObject(ho: HGDIOBJ) -> BOOL;
        fn SelectObject(hdc: HDC, h: HGDIOBJ) -> HGDIOBJ;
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
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
        (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
    }

    pub fn to_wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn load_arrow_cursor() -> HCURSOR {
        unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW_RES) }
    }

    pub fn load_hand_cursor() -> HCURSOR {
        unsafe { LoadCursorW(ptr::null_mut(), IDC_HAND_RES) }
    }

    fn resolve_dwm_set_window_attribute() -> Option<DwmSetWindowAttributeFn> {
        static FN_CACHE: OnceLock<Option<DwmSetWindowAttributeFn>> = OnceLock::new();
        *FN_CACHE.get_or_init(|| unsafe {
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

    fn resolve_get_dpi_for_monitor() -> Option<GetDpiForMonitorFn> {
        static FN_CACHE: OnceLock<Option<GetDpiForMonitorFn>> = OnceLock::new();
        *FN_CACHE.get_or_init(|| unsafe {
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

    fn resolve_get_dpi_for_window() -> Option<GetDpiForWindowFn> {
        static FN_CACHE: OnceLock<Option<GetDpiForWindowFn>> = OnceLock::new();
        *FN_CACHE.get_or_init(|| unsafe {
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

    /// Applies Windows 11 native DWM dark mode, hardware anti-aliased rounded corners (`DWMWCP_ROUND`),
    /// native elevation drop shadow, and `1px` `border_color` chrome.
    ///
    /// Returns `true` when Windows 11 DWM rounded border chrome succeeded (so callers can skip
    /// drawing a square Win32 `FrameRect` that would clip at the rounded corners).
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    pub fn apply_win11_popup_chrome(hwnd: HWND, border_color: COLORREF) -> bool {
        if hwnd.is_null() {
            return false;
        }
        let Some(dwm_set) = resolve_dwm_set_window_attribute() else {
            return false;
        };
        unsafe {
            let dark: BOOL = 1;
            let _ = dwm_set(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark as *const BOOL) as *const c_void,
                std::mem::size_of::<BOOL>() as DWORD,
            );
            let corner: DWORD = DWMWCP_ROUND;
            let hr_corner = dwm_set(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&corner as *const DWORD) as *const c_void,
                std::mem::size_of::<DWORD>() as DWORD,
            );
            let hr_border = dwm_set(
                hwnd,
                DWMWA_BORDER_COLOR,
                (&border_color as *const COLORREF) as *const c_void,
                std::mem::size_of::<COLORREF>() as DWORD,
            );
            hr_corner >= 0 && hr_border >= 0
        }
    }

    /// Queries the work area (`rcWork`) and effective Per-Monitor DPI for the monitor nearest to
    /// `anchor` (with `hwnd_hint` and system DC fallbacks).
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    pub fn query_work_area_and_dpi_for_rect(
        anchor: ScreenRect,
        hwnd_hint: HWND,
    ) -> (ScreenRect, u32) {
        let pt = POINT {
            x: anchor.left.saturating_add(anchor.width().max(0) / 2),
            y: anchor.top.saturating_add(anchor.height().max(0) / 2),
        };
        let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };

        let mut work_area = None;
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
                work_area = Some(ScreenRect::new(
                    mi.rc_work.left,
                    mi.rc_work.top,
                    mi.rc_work.right,
                    mi.rc_work.bottom,
                ));
            }
        }
        let resolved_work = work_area.unwrap_or_else(query_primary_work_area_fallback);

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
        if dpi == 0
            && !hwnd_hint.is_null()
            && let Some(get_win_dpi) = resolve_get_dpi_for_window()
        {
            let d = unsafe { get_win_dpi(hwnd_hint) };
            if d >= 72 {
                dpi = d;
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
        let clamped_dpi = if dpi == 0 {
            BASE_DPI
        } else {
            dpi.clamp(72, 480)
        };
        (resolved_work, clamped_dpi)
    }

    pub fn query_primary_work_area_fallback() -> ScreenRect {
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

    /// Executes `draw` against an offscreen compatible bitmap DC and `BitBlt`s the finished frame
    /// to `target_hdc` in one atomic pass, eliminating GDI flicker during fast candidate/hover updates.
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    pub fn paint_double_buffered<F: FnOnce(HDC)>(
        target_hdc: HDC,
        width: i32,
        height: i32,
        draw: F,
    ) {
        if target_hdc.is_null() || width <= 0 || height <= 0 {
            return;
        }
        let mem_dc = unsafe { CreateCompatibleDC(target_hdc) };
        if mem_dc.is_null() {
            draw(target_hdc);
            return;
        }
        let mem_bmp = unsafe { CreateCompatibleBitmap(target_hdc, width, height) };
        if mem_bmp.is_null() {
            unsafe {
                let _ = DeleteDC(mem_dc);
            }
            draw(target_hdc);
            return;
        }

        let old_bmp = unsafe { SelectObject(mem_dc, mem_bmp as HGDIOBJ) };
        draw(mem_dc);
        unsafe {
            let _ = BitBlt(target_hdc, 0, 0, width, height, mem_dc, 0, 0, SRCCOPY);
            let _ = SelectObject(mem_dc, old_bmp);
            let _ = DeleteObject(mem_bmp as HGDIOBJ);
            let _ = DeleteDC(mem_dc);
        }
    }

    /// Draws a filled rounded rectangle with a `1px` (or `border_width`) solid border.
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    pub fn draw_round_pill(
        hdc: HDC,
        rc: RECT,
        corner_radius: i32,
        fill_color: COLORREF,
        border_color: COLORREF,
        border_width: i32,
    ) {
        if hdc.is_null() || rc.right <= rc.left || rc.bottom <= rc.top {
            return;
        }
        let brush = unsafe { CreateSolidBrush(fill_color) };
        let pen = unsafe { CreatePen(PS_SOLID, border_width.max(1), border_color) };
        let old_brush = if !brush.is_null() {
            unsafe { SelectObject(hdc, brush as HGDIOBJ) }
        } else {
            ptr::null_mut()
        };
        let old_pen = if !pen.is_null() {
            unsafe { SelectObject(hdc, pen as HGDIOBJ) }
        } else {
            ptr::null_mut()
        };
        let diameter = (corner_radius.max(1)) * 2;
        unsafe {
            let _ = RoundRect(
                hdc, rc.left, rc.top, rc.right, rc.bottom, diameter, diameter,
            );
            if !old_pen.is_null() {
                let _ = SelectObject(hdc, old_pen);
            }
            if !old_brush.is_null() {
                let _ = SelectObject(hdc, old_brush);
            }
            if !pen.is_null() {
                let _ = DeleteObject(pen as HGDIOBJ);
            }
            if !brush.is_null() {
                let _ = DeleteObject(brush as HGDIOBJ);
            }
        }
    }

    pub fn create_cleartype_ui_font(height_px: i32, weight: i32) -> HFONT {
        static FACE: OnceLock<Vec<u16>> = OnceLock::new();
        let face = FACE.get_or_init(|| to_wide_z("Yu Gothic UI"));
        unsafe {
            CreateFontW(
                height_px,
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_px_handles_positive_negative_and_zero_symmetrically() {
        assert_eq!(scale_px(0, 144), 0);
        assert_eq!(scale_px(16, 0), 16);
        assert_eq!(scale_px(16, 96), 16);
        assert_eq!(scale_px(-16, 96), -16);
        assert_eq!(scale_px(16, 120), 20);
        assert_eq!(scale_px(-16, 120), -20);
        assert_eq!(scale_px(16, 144), 24);
        assert_eq!(scale_px(-16, 144), -24);
        assert_eq!(scale_px(392, 192), 784);
    }
}
