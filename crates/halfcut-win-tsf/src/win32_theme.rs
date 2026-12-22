//! Per-Monitor High-DPI scaling and multi-monitor work-area discovery for `halfcut-win-tsf`.
//!
//! All visual popup rendering is delegated out-of-process to genuine Microsoft WinUI 3
//! (`halfcut_ui_host.exe`, Windows App SDK 1.8 `DesktopAcrylicBackdrop`); zero Win32 GDI drawing
//! remains in `halfcut_win_tsf.dll`.

/// Standard Win32 100% logical DPI baseline.
pub const BASE_DPI: u32 = 96;

/// Scales a 96-DPI logical pixel dimension symmetrically to `dpi` with nearest-integer rounding.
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
pub mod win32_dpi {
    use std::ffi::c_void;
    use std::sync::OnceLock;

    use super::BASE_DPI;
    use crate::candidate_ui::ScreenRect;

    pub type HWND = *mut c_void;
    pub type HMODULE = *mut c_void;
    pub type HMONITOR = *mut c_void;
    pub type BOOL = i32;
    pub type UINT = u32;
    pub type DWORD = u32;
    pub type HRESULT = i32;

    const SPI_GETWORKAREA: UINT = 0x0030;
    const MONITOR_DEFAULTTONEAREST: DWORD = 0x0000_0002;
    const MDT_EFFECTIVE_DPI: i32 = 0;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct RECT {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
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

    type GetDpiForMonitorFn =
        unsafe extern "system" fn(HMONITOR, i32, *mut UINT, *mut UINT) -> HRESULT;
    type GetDpiForWindowFn = unsafe extern "system" fn(HWND) -> UINT;
    type GetDpiForSystemFn = unsafe extern "system" fn() -> UINT;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(lp_lib_file_name: *const u16) -> HMODULE;
        fn GetModuleHandleW(lp_module_name: *const u16) -> HMODULE;
        fn GetProcAddress(h_module: HMODULE, lp_proc_name: *const u8) -> *const c_void;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn MonitorFromPoint(pt: POINT, dw_flags: DWORD) -> HMONITOR;
        fn GetMonitorInfoW(h_monitor: HMONITOR, lpmi: *mut MONITORINFO) -> BOOL;
        fn SystemParametersInfoW(
            ui_action: UINT,
            ui_param: UINT,
            pv_param: *mut c_void,
            f_win_ini: UINT,
        ) -> BOOL;
    }

    pub fn to_wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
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

    fn resolve_get_dpi_for_system() -> Option<GetDpiForSystemFn> {
        static FN_CACHE: OnceLock<Option<GetDpiForSystemFn>> = OnceLock::new();
        *FN_CACHE.get_or_init(|| unsafe {
            let dll = to_wide_z("user32.dll");
            let mut hmod = GetModuleHandleW(dll.as_ptr());
            if hmod.is_null() {
                hmod = LoadLibraryW(dll.as_ptr());
            }
            if hmod.is_null() {
                return None;
            }
            let raw = GetProcAddress(hmod, c"GetDpiForSystem".as_ptr().cast());
            if raw.is_null() {
                None
            } else {
                Some(std::mem::transmute::<*const c_void, GetDpiForSystemFn>(raw))
            }
        })
    }

    /// Queries the work area (`rcWork`) and effective Per-Monitor DPI for the monitor nearest to
    /// `anchor` (with `hwnd_hint` and `GetDpiForSystem` fallbacks).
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
        if dpi == 0
            && let Some(get_sys_dpi) = resolve_get_dpi_for_system()
        {
            let d = unsafe { get_sys_dpi() };
            if d >= 72 {
                dpi = d;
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
