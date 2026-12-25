//! Complete zero-dependency Windows COM / TSF Text Input Processor (`HalfcutTipService`),
//! `HalfcutEditSession`, `ClassFactory`, `DllMain`, and system-wide `HKLM` / `MSCTF` registration.
//!
//! All COM objects (`ClassFactory`, `HalfcutTipService`, `HalfcutEditSession`) compile on every
//! platform so their exact `#[repr(C)]` multi-vtable tear-offs, reference counting, and edit
//! session pipelines are tested directly under `cargo test` on Linux as well as Windows.

use std::ffi::c_void;
use std::mem::offset_of;
use std::path::PathBuf;
use std::ptr;
use std::sync::Mutex;
#[cfg(target_os = "windows")]
use std::sync::atomic::AtomicPtr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use halfcut_ipc::WireSegment;

use crate::candidate_ui::{CandidatePopupLayout, ScreenRect, is_vertical_caret_rect};
use crate::composition::{
    IpcTransport, TeachSessionSnapshot, TextRange, TransportBackend, TsfEditAction,
    TsfTipController,
};
use crate::daemon_launcher::ensure_daemon_running_async;
use crate::key_mapper::{KeyModifiers, is_excluded_app};
use crate::registry::{
    CLSID_HALFCUT_TIP, GUID_HALFCUT_ATTR_CONVERTED, GUID_HALFCUT_ATTR_INPUT,
    GUID_HALFCUT_ATTR_TARGET_CONVERTED, GUID_HALFCUT_CANDIDATE_UIELEMENT, GUID_PRESERVED_KEY_ALT_TILDE,
    GUID_PRESERVED_KEY_F6, GUID_PRESERVED_KEY_F7, GUID_PRESERVED_KEY_F8, GUID_PRESERVED_KEY_F9,
    GUID_PRESERVED_KEY_F10, GUID_PRESERVED_KEY_F11, GUID_PRESERVED_KEY_KANJI,
    GUID_PRESERVED_KEY_SHIFT_F6, GUID_PRESERVED_KEY_SHIFT_F7, GUID_PRESERVED_KEY_SHIFT_F8,
    GUID_PRESERVED_KEY_SHIFT_F9, GUID_PRESERVED_KEY_SHIFT_F10, Guid,
};
use crate::teach_ui::CtrlDoubleTapDetector;
#[cfg(target_os = "windows")]
use crate::teach_ui::{TeachPopupEvent, TeachPopupLayout};
use crate::translit::ForcedModeBadge;
use crate::tsf_abi::*;

struct PreservedKeySpec {
    guid: Guid,
    prekey: TF_PRESERVEDKEY,
    desc: &'static [u16],
}

const DESC_FORCED_MODE: &[u16] = &[
    b'H' as u16,
    b'a' as u16,
    b'l' as u16,
    b'f' as u16,
    b'c' as u16,
    b'u' as u16,
    b't' as u16,
];
const DESC_F10: &[u16] = &[b'F' as u16, b'1' as u16, b'0' as u16];
const DESC_SHIFT_F10: &[u16] = &[
    b'S' as u16,
    b'h' as u16,
    b'i' as u16,
    b'f' as u16,
    b't' as u16,
    b'+' as u16,
    b'F' as u16,
    b'1' as u16,
    b'0' as u16,
];
const DESC_ONOFF: &[u16] = &[
    b'O' as u16,
    b'n' as u16,
    b'O' as u16,
    b'f' as u16,
    b'f' as u16,
];

const PRESERVED_KEY_SPECS: &[PreservedKeySpec] = &[
    PreservedKeySpec {
        guid: GUID_PRESERVED_KEY_F6,
        prekey: TF_PRESERVEDKEY {
            uVKey: crate::key_mapper::VK_F6 as u32,
            uModifiers: 0,
        },
        desc: DESC_FORCED_MODE,
    },
    PreservedKeySpec {
        guid: GUID_PRESERVED_KEY_SHIFT_F6,
        prekey: TF_PRESERVEDKEY {
            uVKey: crate::key_mapper::VK_F6 as u32,
            uModifiers: TF_MOD_SHIFT,
        },
        desc: DESC_FORCED_MODE,
    },
    PreservedKeySpec {
        guid: GUID_PRESERVED_KEY_F7,
        prekey: TF_PRESERVEDKEY {
            uVKey: crate::key_mapper::VK_F7 as u32,
            uModifiers: 0,
        },
        desc: DESC_FORCED_MODE,
    },
    PreservedKeySpec {
        guid: GUID_PRESERVED_KEY_SHIFT_F7,
        prekey: TF_PRESERVEDKEY {
            uVKey: crate::key_mapper::VK_F7 as u32,
            uModifiers: TF_MOD_SHIFT,
        },
        desc: DESC_FORCED_MODE,
    },
    PreservedKeySpec {
        guid: GUID_PRESERVED_KEY_F8,
        prekey: TF_PRESERVEDKEY {
            uVKey: crate::key_mapper::VK_F8 as u32,
            uModifiers: 0,
        },
        desc: DESC_FORCED_MODE,
    },
    PreservedKeySpec {
        guid: GUID_PRESERVED_KEY_SHIFT_F8,
        prekey: TF_PRESERVEDKEY {
            uVKey: crate::key_mapper::VK_F8 as u32,
            uModifiers: TF_MOD_SHIFT,
        },
        desc: DESC_FORCED_MODE,
    },
    PreservedKeySpec {
        guid: GUID_PRESERVED_KEY_F9,
        prekey: TF_PRESERVEDKEY {
            uVKey: crate::key_mapper::VK_F9 as u32,
            uModifiers: 0,
        },
        desc: DESC_FORCED_MODE,
    },
    PreservedKeySpec {
        guid: GUID_PRESERVED_KEY_SHIFT_F9,
        prekey: TF_PRESERVEDKEY {
            uVKey: crate::key_mapper::VK_F9 as u32,
            uModifiers: TF_MOD_SHIFT,
        },
        desc: DESC_FORCED_MODE,
    },
    PreservedKeySpec {
        guid: GUID_PRESERVED_KEY_F10,
        prekey: TF_PRESERVEDKEY {
            uVKey: crate::key_mapper::VK_F10 as u32,
            uModifiers: 0,
        },
        desc: DESC_F10,
    },
    PreservedKeySpec {
        guid: GUID_PRESERVED_KEY_SHIFT_F10,
        prekey: TF_PRESERVEDKEY {
            uVKey: crate::key_mapper::VK_F10 as u32,
            uModifiers: TF_MOD_SHIFT,
        },
        desc: DESC_SHIFT_F10,
    },
    PreservedKeySpec {
        guid: GUID_PRESERVED_KEY_F11,
        prekey: TF_PRESERVEDKEY {
            uVKey: crate::key_mapper::VK_F11 as u32,
            uModifiers: 0,
        },
        desc: DESC_FORCED_MODE,
    },
    PreservedKeySpec {
        guid: GUID_PRESERVED_KEY_ALT_TILDE,
        prekey: TF_PRESERVEDKEY {
            uVKey: crate::key_mapper::VK_OEM_3 as u32,
            uModifiers: TF_MOD_ALT,
        },
        desc: DESC_ONOFF,
    },
    PreservedKeySpec {
        guid: GUID_PRESERVED_KEY_KANJI,
        prekey: TF_PRESERVEDKEY {
            uVKey: crate::key_mapper::VK_KANJI as u32,
            uModifiers: TF_MOD_IGNORE_ALL_MODIFIER,
        },
        desc: DESC_ONOFF,
    },
    PreservedKeySpec {
        guid: GUID_PRESERVED_KEY_KANJI,
        prekey: TF_PRESERVEDKEY {
            uVKey: crate::key_mapper::VK_OEM_AUTO as u32,
            uModifiers: TF_MOD_IGNORE_ALL_MODIFIER,
        },
        desc: DESC_ONOFF,
    },
    PreservedKeySpec {
        guid: GUID_PRESERVED_KEY_KANJI,
        prekey: TF_PRESERVEDKEY {
            uVKey: crate::key_mapper::VK_OEM_ENLW as u32,
            uModifiers: TF_MOD_IGNORE_ALL_MODIFIER,
        },
        desc: DESC_ONOFF,
    },
];

pub const PRESERVED_KEY_COUNT: u32 = PRESERVED_KEY_SPECS.len() as u32;

pub static DLL_REF_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(target_os = "windows")]
static DLL_HINSTANCE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static NEXT_CLIENT_COOKIE: AtomicU32 = AtomicU32::new(1);

pub fn active_dll_ref_count() -> u32 {
    DLL_REF_COUNT.load(Ordering::Acquire)
}

/// Generates a process-unique 64-bit `client_id` packing `PID` in the upper 32 bits
/// and a monotonic per-process counter in the lower 32 bits.
pub fn next_client_id() -> u64 {
    let cookie = NEXT_CLIENT_COOKIE.fetch_add(1, Ordering::Relaxed) as u64;
    #[cfg(target_os = "windows")]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcessId() -> DWORD;
        }
        ((unsafe { GetCurrentProcessId() } as u64) << 32) | cookie
    }
    #[cfg(not(target_os = "windows"))]
    {
        ((std::process::id() as u64) << 32) | cookie
    }
}

fn current_process_exe_name() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetModuleFileNameW(
                h_module: *mut c_void,
                lp_filename: *mut u16,
                n_size: DWORD,
            ) -> DWORD;
        }
        let mut buf = vec![0u16; 1024];
        let len = unsafe { GetModuleFileNameW(ptr::null_mut(), buf.as_mut_ptr(), buf.len() as DWORD) };
        if len == 0 || (len as usize) >= buf.len() {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        full.rsplit(['\\', '/']).next().map(str::to_owned)
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Allocates a Windows `BSTR` (or a BSTR-layout UTF-16 string on non-Windows for unit tests).
fn alloc_bstr(s: &str) -> *mut u16 {
    let utf16: Vec<u16> = s.encode_utf16().collect();
    #[cfg(target_os = "windows")]
    {
        #[link(name = "oleaut32")]
        unsafe extern "system" {
            fn SysAllocStringLen(psz: *const u16, len: u32) -> *mut u16;
        }
        unsafe { SysAllocStringLen(utf16.as_ptr(), utf16.len() as u32) }
    }
    #[cfg(not(target_os = "windows"))]
    {
        // Match BSTR layout: [u32 byte_len][utf16 code units...][0u16]
        let byte_len = (utf16.len() * 2) as u32;
        let mut words = Vec::with_capacity(utf16.len() + 3);
        words.push((byte_len & 0xFFFF) as u16);
        words.push(((byte_len >> 16) & 0xFFFF) as u16);
        words.extend_from_slice(&utf16);
        words.push(0);
        let boxed = words.into_boxed_slice();
        let raw = Box::into_raw(boxed) as *mut u16;
        unsafe { raw.add(2) }
    }
}

#[cfg(not(target_os = "windows"))]
#[cfg(test)]
pub(crate) unsafe fn read_and_free_test_bstr(bstr: *mut u16) -> String {
    if bstr.is_null() {
        return String::new();
    }
    let base = unsafe { bstr.sub(2) };
    let lo = unsafe { *base } as u32;
    let hi = unsafe { *base.add(1) } as u32;
    let char_len = ((hi << 16) | lo) as usize / 2;
    let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(bstr, char_len) });
    let slice_ptr = ptr::slice_from_raw_parts_mut(base, char_len + 3);
    unsafe {
        drop(Box::from_raw(slice_ptr));
    }
    s
}

#[cfg(target_os = "windows")]
unsafe fn com_task_mem_free(ptr_val: *mut c_void) {
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoTaskMemFree(pv: *mut c_void);
    }
    if !ptr_val.is_null() {
        unsafe {
            CoTaskMemFree(ptr_val);
        }
    }
}

#[cfg(not(target_os = "windows"))]
unsafe fn com_task_mem_free(_ptr_val: *mut c_void) {}

fn query_keyboard_modifiers() -> KeyModifiers {
    #[cfg(target_os = "windows")]
    {
        use crate::key_mapper::{VK_CAPITAL, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetKeyState(n_virt_key: i32) -> i16;
        }
        KeyModifiers {
            shift: unsafe { GetKeyState(VK_SHIFT as i32) } < 0,
            ctrl: unsafe { GetKeyState(VK_CONTROL as i32) } < 0,
            alt: unsafe { GetKeyState(VK_MENU as i32) } < 0,
            win: unsafe { GetKeyState(VK_LWIN as i32) } < 0
                || unsafe { GetKeyState(VK_RWIN as i32) } < 0,
            caps_lock: (unsafe { GetKeyState(VK_CAPITAL as i32) } & 1) != 0,
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        KeyModifiers::none()
    }
}

fn translate_vk_to_ascii_char(vk: u16, lparam: LPARAM, mods: KeyModifiers) -> Option<char> {
    #[cfg(target_os = "windows")]
    {
        use crate::key_mapper::{VK_CAPITAL, VK_SHIFT, is_printable_vk_candidate};
        if mods.ctrl || mods.alt || !is_printable_vk_candidate(vk) {
            return None;
        }
        #[link(name = "user32")]
        unsafe extern "system" {
            fn MapVirtualKeyW(u_code: u32, u_map_type: u32) -> u32;
            fn ToUnicode(
                w_virt_key: u32,
                w_scan_code: u32,
                lp_key_state: *const u8,
                pwsz_buff: *mut u16,
                cch_buff: i32,
                w_flags: u32,
            ) -> i32;
        }
        const MAPVK_VK_TO_VSC: u32 = 0;
        const DONT_CHANGE_KERNEL_KEYBOARD_STATE: u32 = 0x0004;

        let raw_scan = ((lparam as usize) >> 16) & 0xFF;
        let scan_code = if raw_scan != 0 {
            raw_scan as u32
        } else {
            unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) }
        };

        // Synthesize a clean modifier state containing ONLY Shift and CapsLock so a stale
        // VK_KANA lock bit on Japanese Windows can never emit Half-width Katakana.
        let mut key_state = [0u8; 256];
        if mods.shift {
            key_state[VK_SHIFT as usize] = 0x80;
        }
        if mods.caps_lock {
            key_state[VK_CAPITAL as usize] = 0x01;
        }

        let mut utf16_buf = [0u16; 4];
        let count = unsafe {
            ToUnicode(
                vk as u32,
                scan_code,
                key_state.as_ptr(),
                utf16_buf.as_mut_ptr(),
                utf16_buf.len() as i32,
                DONT_CHANGE_KERNEL_KEYBOARD_STATE,
            )
        };
        if count == 1 {
            let code = utf16_buf[0];
            if code == 0x00A5 {
                return Some('\\');
            }
            if (0x21..=0x7E).contains(&code) {
                return Some((code as u8) as char);
            }
        }
        None
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (vk, lparam, mods);
        None
    }
}

pub fn current_dll_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        win_reg::get_this_dll_path().ok().map(PathBuf::from)
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

struct PendingTeachContext {
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    snapshot: TeachSessionSnapshot,
    host_pic: *mut ITfContext,
    #[cfg(target_os = "windows")]
    host_focus_hwnd: *mut c_void,
    #[cfg(target_os = "windows")]
    host_fg_hwnd: *mut c_void,
}

impl Drop for PendingTeachContext {
    fn drop(&mut self) {
        if !self.host_pic.is_null() {
            unsafe {
                com_release(self.host_pic as *mut c_void);
            }
            self.host_pic = ptr::null_mut();
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct DisplayAttrAtoms {
    input: TfGuidAtom,
    converted: TfGuidAtom,
    target_converted: TfGuidAtom,
}

struct TipRuntimeState {
    controller: TsfTipController<Box<dyn TransportBackend + Send>>,
    ctrl_double_tap: CtrlDoubleTapDetector,
    thread_mgr: *mut ITfThreadMgr,
    tid: TfClientId,
    activate_flags: DWORD,
    ui_element_only: bool,
    focus_sink_cookie: DWORD,
    key_sink_advised: bool,
    openclose_comp: *mut ITfCompartment,
    openclose_cookie: DWORD,
    convmode_comp: *mut ITfCompartment,
    convmode_cookie: DWORD,
    attr_atoms: DisplayAttrAtoms,
    composition: *mut ITfComposition,
    last_caret_rect: ScreenRect,
    last_vertical: bool,
    last_popup_layout: Option<CandidatePopupLayout>,
    ui_element: *mut HalfcutCandidateUiElement,
    ui_element_id: DWORD,
    host_allows_ui: bool,
    pending_teach: Option<PendingTeachContext>,
    #[cfg(target_os = "windows")]
    ui_bridge: Option<crate::ui_host_client::win32_bridge::WinUiOverlayBridge>,
}

// Raw COM pointers inside `TipRuntimeState` are accessed only on the apartment-threaded TSF STA
// under `Mutex<TipRuntimeState>`.
unsafe impl Send for TipRuntimeState {}

/// Multi-vtable `#[repr(C)]` COM Text Input Processor object implementing:
/// - `IUnknown` / `ITfTextInputProcessor` / `ITfTextInputProcessorEx` (offset 0)
/// - `ITfKeyEventSink` (`key_sink_vtbl`)
/// - `ITfThreadFocusSink` (`focus_sink_vtbl`)
/// - `ITfCompositionSink` (`comp_sink_vtbl`)
/// - `ITfCompartmentEventSink` (`comp_event_sink_vtbl`)
/// - `ITfDisplayAttributeProvider` (`display_attr_provider_vtbl`)
/// - `ITfFunctionProvider` (`function_provider_vtbl`)
/// - `ITfFnReconversion` (`fn_reconversion_vtbl`)
#[repr(C)]
pub struct HalfcutTipService {
    tip_ex_vtbl: *const ITfTextInputProcessorExVtbl,
    key_sink_vtbl: *const ITfKeyEventSinkVtbl,
    focus_sink_vtbl: *const ITfThreadFocusSinkVtbl,
    comp_sink_vtbl: *const ITfCompositionSinkVtbl,
    comp_event_sink_vtbl: *const ITfCompartmentEventSinkVtbl,
    display_attr_provider_vtbl: *const ITfDisplayAttributeProviderVtbl,
    function_provider_vtbl: *const ITfFunctionProviderVtbl,
    fn_reconversion_vtbl: *const ITfFnReconversionVtbl,
    ref_count: AtomicU32,
    suppress_compartment_sync: AtomicBool,
    state: Mutex<TipRuntimeState>,
}

impl HalfcutTipService {
    pub fn new_boxed_with_backend(backend: Box<dyn TransportBackend + Send>) -> *mut Self {
        DLL_REF_COUNT.fetch_add(1, Ordering::Relaxed);
        let client_id = next_client_id();
        Box::into_raw(Box::new(Self {
            tip_ex_vtbl: &TIP_EX_VTBL,
            key_sink_vtbl: &KEY_EVENT_SINK_VTBL,
            focus_sink_vtbl: &THREAD_FOCUS_SINK_VTBL,
            comp_sink_vtbl: &COMPOSITION_SINK_VTBL,
            comp_event_sink_vtbl: &COMPARTMENT_EVENT_SINK_VTBL,
            display_attr_provider_vtbl: &DISPLAY_ATTR_PROVIDER_VTBL,
            function_provider_vtbl: &FUNCTION_PROVIDER_VTBL,
            fn_reconversion_vtbl: &FN_RECONVERSION_VTBL,
            ref_count: AtomicU32::new(1),
            suppress_compartment_sync: AtomicBool::new(false),
            state: Mutex::new(TipRuntimeState {
                controller: TsfTipController::new(client_id, backend),
                ctrl_double_tap: CtrlDoubleTapDetector::new(),
                thread_mgr: ptr::null_mut(),
                tid: TF_CLIENTID_NULL,
                activate_flags: 0,
                ui_element_only: false,
                focus_sink_cookie: TF_INVALID_COOKIE,
                key_sink_advised: false,
                openclose_comp: ptr::null_mut(),
                openclose_cookie: TF_INVALID_COOKIE,
                convmode_comp: ptr::null_mut(),
                convmode_cookie: TF_INVALID_COOKIE,
                attr_atoms: DisplayAttrAtoms::default(),
                composition: ptr::null_mut(),
                last_caret_rect: ScreenRect::new(100, 100, 102, 124),
                last_vertical: false,
                last_popup_layout: None,
                ui_element: ptr::null_mut(),
                ui_element_id: TF_INVALID_UIELEMENTID,
                host_allows_ui: true,
                pending_teach: None,
                #[cfg(target_os = "windows")]
                ui_bridge: None,
            }),
        }))
    }

    pub fn new_boxed_default() -> *mut Self {
        let transport = IpcTransport::with_default_endpoint().with_dll_path(current_dll_path());
        Self::new_boxed_with_backend(Box::new(transport))
    }

    /// Inspects the most recently computed candidate popup layout (useful for cross-platform tests).
    pub fn last_popup_layout(&self) -> Option<CandidatePopupLayout> {
        self.state
            .lock()
            .ok()
            .and_then(|g| g.last_popup_layout.clone())
    }

    pub fn client_id(&self) -> u64 {
        self.state
            .lock()
            .map(|g| g.controller.client_id())
            .unwrap_or(0)
    }

    pub fn is_ime_enabled(&self) -> bool {
        self.state
            .lock()
            .map(|g| g.controller.is_ime_enabled())
            .unwrap_or(false)
    }

    pub fn is_ui_element_only(&self) -> bool {
        self.state.lock().map(|g| g.ui_element_only).unwrap_or(false)
    }

    pub fn is_host_allowing_ui(&self) -> bool {
        self.state.lock().map(|g| g.host_allows_ui).unwrap_or(true)
    }

    pub fn is_vertical_writing(&self) -> bool {
        self.state.lock().map(|g| g.last_vertical).unwrap_or(false)
    }

    pub fn set_display_attr_atoms(&self, input: TfGuidAtom, converted: TfGuidAtom, target_converted: TfGuidAtom) {
        if let Ok(mut g) = self.state.lock() {
            g.attr_atoms = DisplayAttrAtoms {
                input,
                converted,
                target_converted,
            };
        }
    }

    #[inline]
    unsafe fn from_key_sink(this: *mut c_void) -> *mut Self {
        unsafe { (this as *mut u8).sub(offset_of!(Self, key_sink_vtbl)) as *mut Self }
    }

    #[inline]
    unsafe fn from_focus_sink(this: *mut c_void) -> *mut Self {
        unsafe { (this as *mut u8).sub(offset_of!(Self, focus_sink_vtbl)) as *mut Self }
    }

    #[inline]
    unsafe fn from_comp_sink(this: *mut c_void) -> *mut Self {
        unsafe { (this as *mut u8).sub(offset_of!(Self, comp_sink_vtbl)) as *mut Self }
    }

    #[inline]
    unsafe fn from_comp_event_sink(this: *mut c_void) -> *mut Self {
        unsafe { (this as *mut u8).sub(offset_of!(Self, comp_event_sink_vtbl)) as *mut Self }
    }

    #[inline]
    unsafe fn from_display_attr_provider(this: *mut c_void) -> *mut Self {
        unsafe { (this as *mut u8).sub(offset_of!(Self, display_attr_provider_vtbl)) as *mut Self }
    }

    #[inline]
    unsafe fn from_function_provider(this: *mut c_void) -> *mut Self {
        unsafe { (this as *mut u8).sub(offset_of!(Self, function_provider_vtbl)) as *mut Self }
    }

    #[inline]
    unsafe fn from_fn_reconversion(this: *mut c_void) -> *mut Self {
        unsafe { (this as *mut u8).sub(offset_of!(Self, fn_reconversion_vtbl)) as *mut Self }
    }

    #[inline]
    fn key_sink_ptr(this: *mut Self) -> *mut c_void {
        unsafe { (&raw mut (*this).key_sink_vtbl) as *mut c_void }
    }

    #[inline]
    fn focus_sink_ptr(this: *mut Self) -> *mut c_void {
        unsafe { (&raw mut (*this).focus_sink_vtbl) as *mut c_void }
    }

    #[inline]
    fn comp_sink_ptr(this: *mut Self) -> *mut c_void {
        unsafe { (&raw mut (*this).comp_sink_vtbl) as *mut c_void }
    }

    #[inline]
    fn comp_event_sink_ptr(this: *mut Self) -> *mut c_void {
        unsafe { (&raw mut (*this).comp_event_sink_vtbl) as *mut c_void }
    }

    #[inline]
    fn display_attr_provider_ptr(this: *mut Self) -> *mut c_void {
        unsafe { (&raw mut (*this).display_attr_provider_vtbl) as *mut c_void }
    }

    #[inline]
    fn function_provider_ptr(this: *mut Self) -> *mut c_void {
        unsafe { (&raw mut (*this).function_provider_vtbl) as *mut c_void }
    }

    #[inline]
    fn fn_reconversion_ptr(this: *mut Self) -> *mut c_void {
        unsafe { (&raw mut (*this).fn_reconversion_vtbl) as *mut c_void }
    }

    unsafe fn qi_outer(
        outer: *mut Self,
        riid: *const Guid,
        ppv_object: *mut *mut c_void,
    ) -> HRESULT {
        if ppv_object.is_null() {
            return E_POINTER;
        }
        unsafe {
            *ppv_object = ptr::null_mut();
        }
        if outer.is_null() || riid.is_null() {
            return E_POINTER;
        }
        let iid = unsafe { *riid };
        let out_ptr = if iid == IID_IUNKNOWN
            || iid == IID_ITF_TEXT_INPUT_PROCESSOR
            || iid == IID_ITF_TEXT_INPUT_PROCESSOR_EX
        {
            outer as *mut c_void
        } else if iid == IID_ITF_KEY_EVENT_SINK {
            Self::key_sink_ptr(outer)
        } else if iid == IID_ITF_THREAD_FOCUS_SINK {
            Self::focus_sink_ptr(outer)
        } else if iid == IID_ITF_COMPOSITION_SINK {
            Self::comp_sink_ptr(outer)
        } else if iid == IID_ITF_COMPARTMENT_EVENT_SINK {
            Self::comp_event_sink_ptr(outer)
        } else if iid == IID_ITF_DISPLAY_ATTRIBUTE_PROVIDER {
            Self::display_attr_provider_ptr(outer)
        } else if iid == IID_ITF_FUNCTION_PROVIDER {
            Self::function_provider_ptr(outer)
        } else if iid == IID_ITF_FN_RECONVERSION || iid == IID_ITF_FUNCTION {
            Self::fn_reconversion_ptr(outer)
        } else {
            return E_NOINTERFACE;
        };

        unsafe {
            *ppv_object = out_ptr;
            Self::add_ref_outer(outer);
        }
        S_OK
    }

    unsafe fn add_ref_outer(outer: *mut Self) -> ULONG {
        let svc = unsafe { &*outer };
        svc.ref_count.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe fn release_outer(outer: *mut Self) -> ULONG {
        let svc = unsafe { &*outer };
        let prev = svc.ref_count.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            unsafe {
                let _ = tip_deactivate(outer as *mut c_void);
                drop(Box::from_raw(outer));
            }
            DLL_REF_COUNT.fetch_sub(1, Ordering::Release);
        }
        prev.saturating_sub(1)
    }
}

static TIP_EX_VTBL: ITfTextInputProcessorExVtbl = ITfTextInputProcessorExVtbl {
    base: ITfTextInputProcessorVtbl {
        base: IUnknownVtbl {
            query_interface: tip_qi,
            add_ref: tip_add_ref,
            release: tip_release,
        },
        activate: tip_activate,
        deactivate: tip_deactivate,
    },
    activate_ex: tip_activate_ex,
};

static KEY_EVENT_SINK_VTBL: ITfKeyEventSinkVtbl = ITfKeyEventSinkVtbl {
    base: IUnknownVtbl {
        query_interface: key_sink_qi,
        add_ref: key_sink_add_ref,
        release: key_sink_release,
    },
    on_set_focus: key_sink_on_set_focus,
    on_test_key_down: key_sink_on_test_key_down,
    on_test_key_up: key_sink_on_test_key_up,
    on_key_down: key_sink_on_key_down,
    on_key_up: key_sink_on_key_up,
    on_preserved_key: key_sink_on_preserved_key,
};

static THREAD_FOCUS_SINK_VTBL: ITfThreadFocusSinkVtbl = ITfThreadFocusSinkVtbl {
    base: IUnknownVtbl {
        query_interface: focus_sink_qi,
        add_ref: focus_sink_add_ref,
        release: focus_sink_release,
    },
    on_set_thread_focus: focus_sink_on_set,
    on_kill_thread_focus: focus_sink_on_kill,
};

static COMPOSITION_SINK_VTBL: ITfCompositionSinkVtbl = ITfCompositionSinkVtbl {
    base: IUnknownVtbl {
        query_interface: comp_sink_qi,
        add_ref: comp_sink_add_ref,
        release: comp_sink_release,
    },
    on_composition_terminated: comp_sink_on_terminated,
};

static COMPARTMENT_EVENT_SINK_VTBL: ITfCompartmentEventSinkVtbl = ITfCompartmentEventSinkVtbl {
    base: IUnknownVtbl {
        query_interface: comp_ev_qi,
        add_ref: comp_ev_add_ref,
        release: comp_ev_release,
    },
    on_change: comp_ev_on_change,
};

static DISPLAY_ATTR_PROVIDER_VTBL: ITfDisplayAttributeProviderVtbl =
    ITfDisplayAttributeProviderVtbl {
        base: IUnknownVtbl {
            query_interface: dap_qi,
            add_ref: dap_add_ref,
            release: dap_release,
        },
        enum_display_attribute_info: dap_enum_info,
        get_display_attribute_info: dap_get_info,
    };

static FUNCTION_PROVIDER_VTBL: ITfFunctionProviderVtbl = ITfFunctionProviderVtbl {
    base: IUnknownVtbl {
        query_interface: fp_qi,
        add_ref: fp_add_ref,
        release: fp_release,
    },
    get_type: fp_get_type,
    get_description: fp_get_description,
    get_function: fp_get_function,
};

static FN_RECONVERSION_VTBL: ITfFnReconversionVtbl = ITfFnReconversionVtbl {
    base: IUnknownVtbl {
        query_interface: reconv_qi,
        add_ref: reconv_add_ref,
        release: reconv_release,
    },
    get_display_name: reconv_get_display_name,
    query_range: reconv_query_range,
    get_reconversion: reconv_get_reconversion,
    reconvert: reconv_reconvert,
};

unsafe extern "system" fn tip_qi(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> HRESULT {
    unsafe { HalfcutTipService::qi_outer(this as *mut HalfcutTipService, riid, ppv) }
}
unsafe extern "system" fn tip_add_ref(this: *mut c_void) -> ULONG {
    unsafe { HalfcutTipService::add_ref_outer(this as *mut HalfcutTipService) }
}
unsafe extern "system" fn tip_release(this: *mut c_void) -> ULONG {
    unsafe { HalfcutTipService::release_outer(this as *mut HalfcutTipService) }
}

unsafe extern "system" fn key_sink_qi(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> HRESULT {
    unsafe { HalfcutTipService::qi_outer(HalfcutTipService::from_key_sink(this), riid, ppv) }
}
unsafe extern "system" fn key_sink_add_ref(this: *mut c_void) -> ULONG {
    unsafe { HalfcutTipService::add_ref_outer(HalfcutTipService::from_key_sink(this)) }
}
unsafe extern "system" fn key_sink_release(this: *mut c_void) -> ULONG {
    unsafe { HalfcutTipService::release_outer(HalfcutTipService::from_key_sink(this)) }
}

unsafe extern "system" fn focus_sink_qi(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> HRESULT {
    unsafe { HalfcutTipService::qi_outer(HalfcutTipService::from_focus_sink(this), riid, ppv) }
}
unsafe extern "system" fn focus_sink_add_ref(this: *mut c_void) -> ULONG {
    unsafe { HalfcutTipService::add_ref_outer(HalfcutTipService::from_focus_sink(this)) }
}
unsafe extern "system" fn focus_sink_release(this: *mut c_void) -> ULONG {
    unsafe { HalfcutTipService::release_outer(HalfcutTipService::from_focus_sink(this)) }
}

unsafe extern "system" fn comp_sink_qi(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> HRESULT {
    unsafe { HalfcutTipService::qi_outer(HalfcutTipService::from_comp_sink(this), riid, ppv) }
}
unsafe extern "system" fn comp_sink_add_ref(this: *mut c_void) -> ULONG {
    unsafe { HalfcutTipService::add_ref_outer(HalfcutTipService::from_comp_sink(this)) }
}
unsafe extern "system" fn comp_sink_release(this: *mut c_void) -> ULONG {
    unsafe { HalfcutTipService::release_outer(HalfcutTipService::from_comp_sink(this)) }
}

unsafe extern "system" fn comp_ev_qi(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> HRESULT {
    unsafe { HalfcutTipService::qi_outer(HalfcutTipService::from_comp_event_sink(this), riid, ppv) }
}
unsafe extern "system" fn comp_ev_add_ref(this: *mut c_void) -> ULONG {
    unsafe { HalfcutTipService::add_ref_outer(HalfcutTipService::from_comp_event_sink(this)) }
}
unsafe extern "system" fn comp_ev_release(this: *mut c_void) -> ULONG {
    unsafe { HalfcutTipService::release_outer(HalfcutTipService::from_comp_event_sink(this)) }
}

unsafe extern "system" fn dap_qi(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> HRESULT {
    unsafe {
        HalfcutTipService::qi_outer(HalfcutTipService::from_display_attr_provider(this), riid, ppv)
    }
}
unsafe extern "system" fn dap_add_ref(this: *mut c_void) -> ULONG {
    unsafe { HalfcutTipService::add_ref_outer(HalfcutTipService::from_display_attr_provider(this)) }
}
unsafe extern "system" fn dap_release(this: *mut c_void) -> ULONG {
    unsafe { HalfcutTipService::release_outer(HalfcutTipService::from_display_attr_provider(this)) }
}

unsafe extern "system" fn fp_qi(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> HRESULT {
    unsafe {
        HalfcutTipService::qi_outer(HalfcutTipService::from_function_provider(this), riid, ppv)
    }
}
unsafe extern "system" fn fp_add_ref(this: *mut c_void) -> ULONG {
    unsafe { HalfcutTipService::add_ref_outer(HalfcutTipService::from_function_provider(this)) }
}
unsafe extern "system" fn fp_release(this: *mut c_void) -> ULONG {
    unsafe { HalfcutTipService::release_outer(HalfcutTipService::from_function_provider(this)) }
}

unsafe extern "system" fn reconv_qi(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> HRESULT {
    unsafe { HalfcutTipService::qi_outer(HalfcutTipService::from_fn_reconversion(this), riid, ppv) }
}
unsafe extern "system" fn reconv_add_ref(this: *mut c_void) -> ULONG {
    unsafe { HalfcutTipService::add_ref_outer(HalfcutTipService::from_fn_reconversion(this)) }
}
unsafe extern "system" fn reconv_release(this: *mut c_void) -> ULONG {
    unsafe { HalfcutTipService::release_outer(HalfcutTipService::from_fn_reconversion(this)) }
}

// ============================================================================
// Compartments (`GUID_COMPARTMENT_KEYBOARD_OPENCLOSE` / `INPUTMODE_CONVERSION`)
// ============================================================================

fn conversion_mode_for(ime_enabled: bool, forced: ForcedModeBadge) -> i32 {
    if !ime_enabled {
        return TF_CONVERSIONMODE_ALPHANUMERIC;
    }
    match forced {
        ForcedModeBadge::HalfAscii => TF_CONVERSIONMODE_ALPHANUMERIC,
        ForcedModeBadge::FullAscii => TF_CONVERSIONMODE_FULLSHAPE,
        ForcedModeBadge::Katakana => {
            TF_CONVERSIONMODE_NATIVE
                | TF_CONVERSIONMODE_KATAKANA
                | TF_CONVERSIONMODE_FULLSHAPE
                | TF_CONVERSIONMODE_ROMAN
        }
        ForcedModeBadge::HalfKatakana => {
            TF_CONVERSIONMODE_NATIVE | TF_CONVERSIONMODE_KATAKANA | TF_CONVERSIONMODE_ROMAN
        }
        ForcedModeBadge::Auto | ForcedModeBadge::Hiragana => {
            TF_CONVERSIONMODE_NATIVE | TF_CONVERSIONMODE_FULLSHAPE | TF_CONVERSIONMODE_ROMAN
        }
    }
}

unsafe fn set_compartment_i4(comp: *mut ITfCompartment, tid: TfClientId, val: i32) {
    if comp.is_null() {
        return;
    }
    let var = VARIANT::from_i4(val);
    unsafe {
        let _ = ((*(*comp).lp_vtbl).set_value)(comp as *mut c_void, tid, &var);
    }
}

unsafe fn get_compartment_i4(comp: *mut ITfCompartment) -> Option<i32> {
    if comp.is_null() {
        return None;
    }
    let mut var = VARIANT::empty();
    let hr = unsafe { ((*(*comp).lp_vtbl).get_value)(comp as *mut c_void, &mut var) };
    if hr >= 0 {
        var.as_i4()
    } else {
        None
    }
}

unsafe fn sync_compartments_from_tip(
    svc: &HalfcutTipService,
    openclose: *mut ITfCompartment,
    convmode: *mut ITfCompartment,
    tid: TfClientId,
    ime_enabled: bool,
    forced: ForcedModeBadge,
) {
    if openclose.is_null() && convmode.is_null() {
        return;
    }
    svc.suppress_compartment_sync.store(true, Ordering::Release);
    unsafe {
        set_compartment_i4(openclose, tid, i32::from(ime_enabled));
        set_compartment_i4(convmode, tid, conversion_mode_for(ime_enabled, forced));
    }
    svc.suppress_compartment_sync.store(false, Ordering::Release);
}

unsafe extern "system" fn comp_ev_on_change(this: *mut c_void, rguid: *const Guid) -> HRESULT {
    if this.is_null() || rguid.is_null() {
        return S_OK;
    }
    let outer = unsafe { HalfcutTipService::from_comp_event_sink(this) };
    let svc = unsafe { &*outer };
    if svc.suppress_compartment_sync.load(Ordering::Acquire) {
        return S_OK;
    }
    let guid = unsafe { *rguid };

    let (target_comp, is_openclose) = match svc.state.lock() {
        Ok(g) => {
            if guid == GUID_COMPARTMENT_KEYBOARD_OPENCLOSE && !g.openclose_comp.is_null() {
                unsafe {
                    com_add_ref(g.openclose_comp as *mut c_void);
                }
                (g.openclose_comp, true)
            } else if guid == GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION
                && !g.convmode_comp.is_null()
            {
                unsafe {
                    com_add_ref(g.convmode_comp as *mut c_void);
                }
                (g.convmode_comp, false)
            } else {
                return S_OK;
            }
        }
        Err(_) => return S_OK,
    };

    let val_opt = unsafe { get_compartment_i4(target_comp) };
    unsafe {
        com_release(target_comp as *mut c_void);
    }

    if let Some(val) = val_opt {
        let should_enable = if is_openclose {
            val != 0
        } else {
            (val & TF_CONVERSIONMODE_NATIVE) != 0
        };
        if let Ok(mut g) = svc.state.lock()
            && g.controller.is_ime_enabled() != should_enable
        {
            g.controller.set_ime_enabled(should_enable);
            if !should_enable {
                let _ = g.controller.on_set_focus(false);
                g.last_popup_layout = None;
                #[cfg(target_os = "windows")]
                if let Some(ref b) = g.ui_bridge {
                    b.hide_candidates();
                }
            }
        }
    }
    S_OK
}

// ============================================================================
// Display Attributes (`ITfDisplayAttributeProvider` / `ITfDisplayAttributeInfo`)
// ============================================================================

struct DisplayAttrSpec {
    guid: Guid,
    desc: &'static str,
    attr: TF_DISPLAYATTRIBUTE,
}

const DISPLAY_ATTR_SPECS: &[DisplayAttrSpec] = &[
    DisplayAttrSpec {
        guid: GUID_HALFCUT_ATTR_INPUT,
        desc: "Halfcut Input",
        attr: TF_DISPLAYATTRIBUTE {
            crText: TF_DA_COLOR {
                r#type: TF_CT_NONE,
                value: 0,
            },
            crBk: TF_DA_COLOR {
                r#type: TF_CT_NONE,
                value: 0,
            },
            lsStyle: TF_LS_DOT,
            fBoldLine: 0,
            crLine: TF_DA_COLOR {
                r#type: TF_CT_NONE,
                value: 0,
            },
            bAttr: TF_ATTR_INPUT,
        },
    },
    DisplayAttrSpec {
        guid: GUID_HALFCUT_ATTR_CONVERTED,
        desc: "Halfcut Converted",
        attr: TF_DISPLAYATTRIBUTE {
            crText: TF_DA_COLOR {
                r#type: TF_CT_NONE,
                value: 0,
            },
            crBk: TF_DA_COLOR {
                r#type: TF_CT_NONE,
                value: 0,
            },
            lsStyle: TF_LS_SOLID,
            fBoldLine: 0,
            crLine: TF_DA_COLOR {
                r#type: TF_CT_NONE,
                value: 0,
            },
            bAttr: TF_ATTR_CONVERTED,
        },
    },
    DisplayAttrSpec {
        guid: GUID_HALFCUT_ATTR_TARGET_CONVERTED,
        desc: "Halfcut Focused Segment",
        attr: TF_DISPLAYATTRIBUTE {
            crText: TF_DA_COLOR {
                r#type: TF_CT_NONE,
                value: 0,
            },
            crBk: TF_DA_COLOR {
                r#type: TF_CT_NONE,
                value: 0,
            },
            lsStyle: TF_LS_SOLID,
            fBoldLine: 1,
            crLine: TF_DA_COLOR {
                r#type: TF_CT_NONE,
                value: 0,
            },
            bAttr: TF_ATTR_TARGET_CONVERTED,
        },
    },
];

#[repr(C)]
struct HalfcutDisplayAttrInfo {
    lp_vtbl: *const ITfDisplayAttributeInfoVtbl,
    ref_count: AtomicU32,
    guid: Guid,
    desc: &'static str,
    attr: Mutex<TF_DISPLAYATTRIBUTE>,
    default_attr: TF_DISPLAYATTRIBUTE,
}

static DISPLAY_ATTR_INFO_VTBL: ITfDisplayAttributeInfoVtbl = ITfDisplayAttributeInfoVtbl {
    base: IUnknownVtbl {
        query_interface: dai_qi,
        add_ref: dai_add_ref,
        release: dai_release,
    },
    get_guid: dai_get_guid,
    get_description: dai_get_desc,
    get_attribute_info: dai_get_info,
    set_attribute_info: dai_set_info,
    reset: dai_reset,
};

impl HalfcutDisplayAttrInfo {
    fn new_boxed(spec: &DisplayAttrSpec) -> *mut Self {
        DLL_REF_COUNT.fetch_add(1, Ordering::Relaxed);
        Box::into_raw(Box::new(Self {
            lp_vtbl: &DISPLAY_ATTR_INFO_VTBL,
            ref_count: AtomicU32::new(1),
            guid: spec.guid,
            desc: spec.desc,
            attr: Mutex::new(spec.attr),
            default_attr: spec.attr,
        }))
    }
}

unsafe extern "system" fn dai_qi(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe { *ppv = ptr::null_mut() };
    if this.is_null() || riid.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { *riid };
    if iid == IID_IUNKNOWN || iid == IID_ITF_DISPLAY_ATTRIBUTE_INFO {
        unsafe {
            *ppv = this;
            dai_add_ref(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn dai_add_ref(this: *mut c_void) -> ULONG {
    let info = unsafe { &*(this as *const HalfcutDisplayAttrInfo) };
    info.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn dai_release(this: *mut c_void) -> ULONG {
    let info = unsafe { &*(this as *const HalfcutDisplayAttrInfo) };
    let prev = info.ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        unsafe { drop(Box::from_raw(this as *mut HalfcutDisplayAttrInfo)) };
        DLL_REF_COUNT.fetch_sub(1, Ordering::Release);
    }
    prev.saturating_sub(1)
}

unsafe extern "system" fn dai_get_guid(this: *mut c_void, pguid: *mut Guid) -> HRESULT {
    if this.is_null() || pguid.is_null() {
        return E_POINTER;
    }
    let info = unsafe { &*(this as *const HalfcutDisplayAttrInfo) };
    unsafe { *pguid = info.guid };
    S_OK
}

unsafe extern "system" fn dai_get_desc(this: *mut c_void, pbstr_desc: *mut *mut u16) -> HRESULT {
    if this.is_null() || pbstr_desc.is_null() {
        return E_POINTER;
    }
    let info = unsafe { &*(this as *const HalfcutDisplayAttrInfo) };
    unsafe { *pbstr_desc = alloc_bstr(info.desc) };
    S_OK
}

unsafe extern "system" fn dai_get_info(
    this: *mut c_void,
    pda: *mut TF_DISPLAYATTRIBUTE,
) -> HRESULT {
    if this.is_null() || pda.is_null() {
        return E_POINTER;
    }
    let info = unsafe { &*(this as *const HalfcutDisplayAttrInfo) };
    let Ok(g) = info.attr.lock() else {
        return E_FAIL;
    };
    unsafe { *pda = *g };
    S_OK
}

unsafe extern "system" fn dai_set_info(
    this: *mut c_void,
    pda: *const TF_DISPLAYATTRIBUTE,
) -> HRESULT {
    if this.is_null() || pda.is_null() {
        return E_POINTER;
    }
    let info = unsafe { &*(this as *const HalfcutDisplayAttrInfo) };
    let Ok(mut g) = info.attr.lock() else {
        return E_FAIL;
    };
    *g = unsafe { *pda };
    S_OK
}

unsafe extern "system" fn dai_reset(this: *mut c_void) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    let info = unsafe { &*(this as *const HalfcutDisplayAttrInfo) };
    let Ok(mut g) = info.attr.lock() else {
        return E_FAIL;
    };
    *g = info.default_attr;
    S_OK
}

#[repr(C)]
struct HalfcutEnumDisplayAttrInfo {
    lp_vtbl: *const IEnumTfDisplayAttributeInfoVtbl,
    ref_count: AtomicU32,
    index: AtomicU32,
}

static ENUM_DISPLAY_ATTR_INFO_VTBL: IEnumTfDisplayAttributeInfoVtbl =
    IEnumTfDisplayAttributeInfoVtbl {
        base: IUnknownVtbl {
            query_interface: edai_qi,
            add_ref: edai_add_ref,
            release: edai_release,
        },
        clone: edai_clone,
        next: edai_next,
        reset: edai_reset,
        skip: edai_skip,
    };

impl HalfcutEnumDisplayAttrInfo {
    fn new_boxed(start_index: u32) -> *mut Self {
        DLL_REF_COUNT.fetch_add(1, Ordering::Relaxed);
        Box::into_raw(Box::new(Self {
            lp_vtbl: &ENUM_DISPLAY_ATTR_INFO_VTBL,
            ref_count: AtomicU32::new(1),
            index: AtomicU32::new(start_index),
        }))
    }
}

unsafe extern "system" fn edai_qi(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe { *ppv = ptr::null_mut() };
    if this.is_null() || riid.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { *riid };
    if iid == IID_IUNKNOWN || iid == IID_IENUM_TF_DISPLAY_ATTRIBUTE_INFO {
        unsafe {
            *ppv = this;
            edai_add_ref(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn edai_add_ref(this: *mut c_void) -> ULONG {
    let e = unsafe { &*(this as *const HalfcutEnumDisplayAttrInfo) };
    e.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn edai_release(this: *mut c_void) -> ULONG {
    let e = unsafe { &*(this as *const HalfcutEnumDisplayAttrInfo) };
    let prev = e.ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        unsafe { drop(Box::from_raw(this as *mut HalfcutEnumDisplayAttrInfo)) };
        DLL_REF_COUNT.fetch_sub(1, Ordering::Release);
    }
    prev.saturating_sub(1)
}

unsafe extern "system" fn edai_clone(this: *mut c_void, pp_enum: *mut *mut c_void) -> HRESULT {
    if this.is_null() || pp_enum.is_null() {
        return E_POINTER;
    }
    let e = unsafe { &*(this as *const HalfcutEnumDisplayAttrInfo) };
    let idx = e.index.load(Ordering::Acquire);
    unsafe { *pp_enum = HalfcutEnumDisplayAttrInfo::new_boxed(idx) as *mut c_void };
    S_OK
}

unsafe extern "system" fn edai_next(
    this: *mut c_void,
    ul_count: ULONG,
    rg_info: *mut *mut c_void,
    pc_fetched: *mut ULONG,
) -> HRESULT {
    if this.is_null() || rg_info.is_null() {
        return E_POINTER;
    }
    let e = unsafe { &*(this as *const HalfcutEnumDisplayAttrInfo) };
    let mut fetched: ULONG = 0;
    while fetched < ul_count {
        let cur = e.index.load(Ordering::Acquire) as usize;
        if cur >= DISPLAY_ATTR_SPECS.len() {
            break;
        }
        e.index.store((cur + 1) as u32, Ordering::Release);
        let obj = HalfcutDisplayAttrInfo::new_boxed(&DISPLAY_ATTR_SPECS[cur]);
        unsafe { *rg_info.add(fetched as usize) = obj as *mut c_void };
        fetched += 1;
    }
    if !pc_fetched.is_null() {
        unsafe { *pc_fetched = fetched };
    }
    if fetched == ul_count { S_OK } else { S_FALSE }
}

unsafe extern "system" fn edai_reset(this: *mut c_void) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    let e = unsafe { &*(this as *const HalfcutEnumDisplayAttrInfo) };
    e.index.store(0, Ordering::Release);
    S_OK
}

unsafe extern "system" fn edai_skip(this: *mut c_void, ul_count: ULONG) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    let e = unsafe { &*(this as *const HalfcutEnumDisplayAttrInfo) };
    let cur = e.index.load(Ordering::Acquire);
    let max = DISPLAY_ATTR_SPECS.len() as u32;
    let next = cur.saturating_add(ul_count).min(max);
    e.index.store(next, Ordering::Release);
    if cur.saturating_add(ul_count) <= max {
        S_OK
    } else {
        S_FALSE
    }
}

unsafe extern "system" fn dap_enum_info(
    _this: *mut c_void,
    pp_enum: *mut *mut c_void,
) -> HRESULT {
    if pp_enum.is_null() {
        return E_POINTER;
    }
    unsafe { *pp_enum = HalfcutEnumDisplayAttrInfo::new_boxed(0) as *mut c_void };
    S_OK
}

unsafe extern "system" fn dap_get_info(
    _this: *mut c_void,
    guid: *const Guid,
    pp_info: *mut *mut c_void,
) -> HRESULT {
    if pp_info.is_null() {
        return E_POINTER;
    }
    unsafe { *pp_info = ptr::null_mut() };
    if guid.is_null() {
        return E_POINTER;
    }
    let target = unsafe { *guid };
    for spec in DISPLAY_ATTR_SPECS {
        if spec.guid == target {
            unsafe { *pp_info = HalfcutDisplayAttrInfo::new_boxed(spec) as *mut c_void };
            return S_OK;
        }
    }
    E_INVALIDARG
}

// ============================================================================
// Function Provider & Reconversion (`ITfFunctionProvider` / `ITfFnReconversion`)
// ============================================================================

unsafe extern "system" fn fp_get_type(_this: *mut c_void, pguid: *mut Guid) -> HRESULT {
    if pguid.is_null() {
        return E_POINTER;
    }
    unsafe { *pguid = CLSID_HALFCUT_TIP };
    S_OK
}

unsafe extern "system" fn fp_get_description(
    _this: *mut c_void,
    pbstr_desc: *mut *mut u16,
) -> HRESULT {
    if pbstr_desc.is_null() {
        return E_POINTER;
    }
    unsafe { *pbstr_desc = alloc_bstr("Halfcut IME Functions") };
    S_OK
}

unsafe extern "system" fn fp_get_function(
    this: *mut c_void,
    rguid: *const Guid,
    riid: *const Guid,
    ppunk: *mut *mut c_void,
) -> HRESULT {
    if ppunk.is_null() {
        return E_POINTER;
    }
    unsafe { *ppunk = ptr::null_mut() };
    if this.is_null() || rguid.is_null() || riid.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { *riid };
    let guid = unsafe { *rguid };
    if (guid == GUID_SYSTEM_FUNCTIONPROVIDER || guid == CLSID_HALFCUT_TIP || guid == IID_ITF_FN_RECONVERSION)
        && (iid == IID_ITF_FN_RECONVERSION || iid == IID_ITF_FUNCTION || iid == IID_IUNKNOWN)
    {
        let outer = unsafe { HalfcutTipService::from_function_provider(this) };
        unsafe {
            *ppunk = HalfcutTipService::fn_reconversion_ptr(outer);
            HalfcutTipService::add_ref_outer(outer);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn reconv_get_display_name(
    _this: *mut c_void,
    pbstr_name: *mut *mut u16,
) -> HRESULT {
    if pbstr_name.is_null() {
        return E_POINTER;
    }
    unsafe { *pbstr_name = alloc_bstr("再変換") };
    S_OK
}

unsafe extern "system" fn reconv_query_range(
    _this: *mut c_void,
    p_range: *mut ITfRange,
    pp_new_range: *mut *mut ITfRange,
    pf_convertable: *mut BOOL,
) -> HRESULT {
    if pp_new_range.is_null() || pf_convertable.is_null() {
        return E_POINTER;
    }
    unsafe {
        *pp_new_range = ptr::null_mut();
        *pf_convertable = 0;
    }
    if p_range.is_null() {
        return E_POINTER;
    }
    let mut cloned: *mut ITfRange = ptr::null_mut();
    let hr = unsafe { ((*(*p_range).lp_vtbl).clone_range)(p_range as *mut c_void, &mut cloned) };
    if hr >= 0 && !cloned.is_null() {
        unsafe {
            *pp_new_range = cloned;
            *pf_convertable = 1;
        }
        S_OK
    } else {
        S_FALSE
    }
}

unsafe extern "system" fn reconv_get_reconversion(
    _this: *mut c_void,
    _p_range: *mut ITfRange,
    pp_cand_list: *mut *mut c_void,
) -> HRESULT {
    if !pp_cand_list.is_null() {
        unsafe { *pp_cand_list = ptr::null_mut() };
    }
    E_NOINTERFACE
}

unsafe extern "system" fn reconv_reconvert(this: *mut c_void, p_range: *mut ITfRange) -> HRESULT {
    if this.is_null() || p_range.is_null() {
        return E_POINTER;
    }
    let outer = unsafe { HalfcutTipService::from_fn_reconversion(this) };
    let svc = unsafe { &*outer };
    let (ptim, tid) = match svc.state.lock() {
        Ok(g) => {
            if g.thread_mgr.is_null() {
                return E_FAIL;
            }
            unsafe { com_add_ref(g.thread_mgr as *mut c_void) };
            (g.thread_mgr, g.tid)
        }
        Err(_) => return E_FAIL,
    };
    let target_pic = unsafe { resolve_top_context_from_thread_mgr(ptim) };
    unsafe { com_release(ptim as *mut c_void) };
    if target_pic.is_null() {
        return E_FAIL;
    }
    let hr = unsafe { request_reconvert_on_context(outer, target_pic, tid, Some(p_range)) };
    unsafe { com_release(target_pic as *mut c_void) };
    hr
}

// ============================================================================
// UI-less Candidate List UIElement (`ITfCandidateListUIElement`)
// ============================================================================

struct CandidateUiElemState {
    items: Vec<String>,
    selected_idx: u32,
    page_size: u32,
    shown: bool,
}

#[repr(C)]
struct HalfcutCandidateUiElement {
    lp_vtbl: *const ITfCandidateListUIElementVtbl,
    ref_count: AtomicU32,
    data: Mutex<CandidateUiElemState>,
}

static CAND_UI_ELEMENT_VTBL: ITfCandidateListUIElementVtbl = ITfCandidateListUIElementVtbl {
    base: ITfUIElementVtbl {
        base: IUnknownVtbl {
            query_interface: cuie_qi,
            add_ref: cuie_add_ref,
            release: cuie_release,
        },
        get_description: cuie_get_description,
        get_guid: cuie_get_guid,
        show: cuie_show,
        is_shown: cuie_is_shown,
    },
    get_updated_flags: cuie_get_updated_flags,
    get_document_mgr: cuie_get_document_mgr,
    get_count: cuie_get_count,
    get_selection: cuie_get_selection,
    get_string: cuie_get_string,
    get_page_index: cuie_get_page_index,
    set_page_index: cuie_set_page_index,
    get_current_page: cuie_get_current_page,
};

impl HalfcutCandidateUiElement {
    fn new_boxed() -> *mut Self {
        DLL_REF_COUNT.fetch_add(1, Ordering::Relaxed);
        Box::into_raw(Box::new(Self {
            lp_vtbl: &CAND_UI_ELEMENT_VTBL,
            ref_count: AtomicU32::new(1),
            data: Mutex::new(CandidateUiElemState {
                items: Vec::new(),
                selected_idx: 0,
                page_size: 9,
                shown: false,
            }),
        }))
    }

    fn update(&self, items: &[String], selected_idx: usize, page_size: u8) {
        if let Ok(mut g) = self.data.lock() {
            g.items = items.to_vec();
            g.selected_idx = selected_idx as u32;
            g.page_size = page_size.clamp(1, 9) as u32;
        }
    }
}

unsafe extern "system" fn cuie_qi(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe { *ppv = ptr::null_mut() };
    if this.is_null() || riid.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { *riid };
    if iid == IID_IUNKNOWN || iid == IID_ITF_UI_ELEMENT || iid == IID_ITF_CANDIDATE_LIST_UI_ELEMENT
    {
        unsafe {
            *ppv = this;
            cuie_add_ref(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn cuie_add_ref(this: *mut c_void) -> ULONG {
    let e = unsafe { &*(this as *const HalfcutCandidateUiElement) };
    e.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn cuie_release(this: *mut c_void) -> ULONG {
    let e = unsafe { &*(this as *const HalfcutCandidateUiElement) };
    let prev = e.ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        unsafe { drop(Box::from_raw(this as *mut HalfcutCandidateUiElement)) };
        DLL_REF_COUNT.fetch_sub(1, Ordering::Release);
    }
    prev.saturating_sub(1)
}

unsafe extern "system" fn cuie_get_description(
    _this: *mut c_void,
    pbstr_desc: *mut *mut u16,
) -> HRESULT {
    if pbstr_desc.is_null() {
        return E_POINTER;
    }
    unsafe { *pbstr_desc = alloc_bstr("Halfcut Candidate List") };
    S_OK
}

unsafe extern "system" fn cuie_get_guid(_this: *mut c_void, pguid: *mut Guid) -> HRESULT {
    if pguid.is_null() {
        return E_POINTER;
    }
    unsafe { *pguid = GUID_HALFCUT_CANDIDATE_UIELEMENT };
    S_OK
}

unsafe extern "system" fn cuie_show(this: *mut c_void, b_show: BOOL) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    let e = unsafe { &*(this as *const HalfcutCandidateUiElement) };
    if let Ok(mut g) = e.data.lock() {
        g.shown = b_show != 0;
    }
    S_OK
}

unsafe extern "system" fn cuie_is_shown(this: *mut c_void, pb_show: *mut BOOL) -> HRESULT {
    if this.is_null() || pb_show.is_null() {
        return E_POINTER;
    }
    let e = unsafe { &*(this as *const HalfcutCandidateUiElement) };
    let shown = e.data.lock().map(|g| g.shown).unwrap_or(false);
    unsafe { *pb_show = i32::from(shown) };
    S_OK
}

unsafe extern "system" fn cuie_get_updated_flags(
    _this: *mut c_void,
    pdw_flags: *mut DWORD,
) -> HRESULT {
    if pdw_flags.is_null() {
        return E_POINTER;
    }
    unsafe {
        *pdw_flags = TF_CLUIE_COUNT
            | TF_CLUIE_SELECTION
            | TF_CLUIE_STRING
            | TF_CLUIE_PAGEINDEX
            | TF_CLUIE_CURRENTPAGE;
    }
    S_OK
}

unsafe extern "system" fn cuie_get_document_mgr(
    _this: *mut c_void,
    ppdim: *mut *mut ITfDocumentMgr,
) -> HRESULT {
    if ppdim.is_null() {
        return E_POINTER;
    }
    unsafe { *ppdim = ptr::null_mut() };
    S_FALSE
}

unsafe extern "system" fn cuie_get_count(this: *mut c_void, pu_count: *mut u32) -> HRESULT {
    if this.is_null() || pu_count.is_null() {
        return E_POINTER;
    }
    let e = unsafe { &*(this as *const HalfcutCandidateUiElement) };
    let n = e.data.lock().map(|g| g.items.len() as u32).unwrap_or(0);
    unsafe { *pu_count = n };
    S_OK
}

unsafe extern "system" fn cuie_get_selection(this: *mut c_void, pu_index: *mut u32) -> HRESULT {
    if this.is_null() || pu_index.is_null() {
        return E_POINTER;
    }
    let e = unsafe { &*(this as *const HalfcutCandidateUiElement) };
    let idx = e.data.lock().map(|g| g.selected_idx).unwrap_or(0);
    unsafe { *pu_index = idx };
    S_OK
}

unsafe extern "system" fn cuie_get_string(
    this: *mut c_void,
    u_index: u32,
    pstr: *mut *mut u16,
) -> HRESULT {
    if this.is_null() || pstr.is_null() {
        return E_POINTER;
    }
    unsafe { *pstr = ptr::null_mut() };
    let e = unsafe { &*(this as *const HalfcutCandidateUiElement) };
    let Ok(g) = e.data.lock() else {
        return E_FAIL;
    };
    let Some(s) = g.items.get(u_index as usize) else {
        return E_INVALIDARG;
    };
    unsafe { *pstr = alloc_bstr(s) };
    S_OK
}

unsafe extern "system" fn cuie_get_page_index(
    this: *mut c_void,
    p_index: *mut u32,
    u_size: u32,
    pu_page_cnt: *mut u32,
) -> HRESULT {
    if this.is_null() || pu_page_cnt.is_null() {
        return E_POINTER;
    }
    let e = unsafe { &*(this as *const HalfcutCandidateUiElement) };
    let Ok(g) = e.data.lock() else {
        return E_FAIL;
    };
    let ps = g.page_size.max(1);
    let total = g.items.len() as u32;
    let page_cnt = if total == 0 {
        0
    } else {
        total.div_ceil(ps)
    };
    unsafe { *pu_page_cnt = page_cnt };
    if !p_index.is_null() {
        let to_write = page_cnt.min(u_size);
        for i in 0..to_write {
            unsafe { *p_index.add(i as usize) = i * ps };
        }
    }
    S_OK
}

unsafe extern "system" fn cuie_set_page_index(
    this: *mut c_void,
    p_index: *mut u32,
    u_page_cnt: u32,
) -> HRESULT {
    if this.is_null() || p_index.is_null() || u_page_cnt == 0 {
        return E_INVALIDARG;
    }
    let e = unsafe { &*(this as *const HalfcutCandidateUiElement) };
    if let Ok(mut g) = e.data.lock() {
        let first = unsafe { *p_index };
        g.selected_idx = first.min(g.items.len().saturating_sub(1) as u32);
    }
    S_OK
}

unsafe extern "system" fn cuie_get_current_page(this: *mut c_void, pu_page: *mut u32) -> HRESULT {
    if this.is_null() || pu_page.is_null() {
        return E_POINTER;
    }
    let e = unsafe { &*(this as *const HalfcutCandidateUiElement) };
    let Ok(g) = e.data.lock() else {
        return E_FAIL;
    };
    let ps = g.page_size.max(1);
    unsafe { *pu_page = g.selected_idx / ps };
    S_OK
}

// ============================================================================
// Context Probe (`ReadOnly`, `InputScope`, `VerticalWriting`, Surrounding Text)
// ============================================================================

#[derive(Default)]
struct ContextProbe {
    read_only: bool,
    password: bool,
    private: bool,
    has_selection: bool,
    vertical: Option<bool>,
    before_text: String,
    after_text: String,
    selected_text: String,
}

unsafe fn range_read_text(range: *mut ITfRange, ec: TfEditCookie, max_chars: usize) -> String {
    if range.is_null() || max_chars == 0 {
        return String::new();
    }
    let mut buf = vec![0u16; max_chars];
    let mut fetched: ULONG = 0;
    let hr = unsafe {
        ((*(*range).lp_vtbl).get_text)(
            range as *mut c_void,
            ec,
            0,
            buf.as_mut_ptr(),
            buf.len() as ULONG,
            &mut fetched,
        )
    };
    if hr >= 0 && fetched > 0 {
        let n = (fetched as usize).min(buf.len());
        String::from_utf16_lossy(&buf[..n])
    } else {
        String::new()
    }
}

unsafe fn is_context_read_only(pic: *mut ITfContext) -> bool {
    if pic.is_null() {
        return false;
    }
    let vtbl = unsafe { &*(*pic).lp_vtbl };
    let fn_ptr = vtbl.get_status as usize;
    if fn_ptr == 0 {
        return false;
    }
    let mut status = TS_STATUS::default();
    let hr = unsafe { (vtbl.get_status)(pic as *mut c_void, &mut status) };
    hr >= 0 && (status.dwDynamicFlags & TS_SD_READONLY) != 0
}

#[repr(C)]
struct HalfcutProbeEditSession {
    lp_vtbl: *const ITfEditSessionVtbl,
    ref_count: AtomicU32,
    context: *mut ITfContext,
    read_surrounding: bool,
    read_selection_text: bool,
    probe: Mutex<ContextProbe>,
}

static PROBE_EDIT_SESSION_VTBL: ITfEditSessionVtbl = ITfEditSessionVtbl {
    base: IUnknownVtbl {
        query_interface: probe_es_qi,
        add_ref: probe_es_add_ref,
        release: probe_es_release,
    },
    do_edit_session: probe_es_do,
};

unsafe extern "system" fn probe_es_qi(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe { *ppv = ptr::null_mut() };
    if this.is_null() || riid.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { *riid };
    if iid == IID_IUNKNOWN || iid == IID_ITF_EDIT_SESSION {
        unsafe {
            *ppv = this;
            probe_es_add_ref(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn probe_es_add_ref(this: *mut c_void) -> ULONG {
    let es = unsafe { &*(this as *const HalfcutProbeEditSession) };
    es.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn probe_es_release(this: *mut c_void) -> ULONG {
    let es = unsafe { &*(this as *const HalfcutProbeEditSession) };
    let prev = es.ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        unsafe {
            let boxed = Box::from_raw(this as *mut HalfcutProbeEditSession);
            com_release(boxed.context as *mut c_void);
        }
    }
    prev.saturating_sub(1)
}

unsafe extern "system" fn probe_es_do(this: *mut c_void, ec: TfEditCookie) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    let es = unsafe { &*(this as *const HalfcutProbeEditSession) };
    let mut out = ContextProbe::default();
    let pic = es.context;
    if pic.is_null() {
        return E_FAIL;
    }
    out.read_only = unsafe { is_context_read_only(pic) };
    let ctx_vtbl = unsafe { &*(*pic).lp_vtbl };
    if (ctx_vtbl.get_selection as usize) == 0 {
        if let Ok(mut g) = es.probe.lock() {
            *g = out;
        }
        return S_OK;
    }

    let mut sel = TF_SELECTION {
        range: ptr::null_mut(),
        style: TF_SELECTIONSTYLE {
            ase: TF_AE_NONE,
            fInterimChar: 0,
        },
    };
    let mut fetched: ULONG = 0;
    let hr_sel = unsafe {
        (ctx_vtbl.get_selection)(pic as *mut c_void, ec, TF_DEFAULT_SELECTION, 1, &mut sel, &mut fetched)
    };
    if hr_sel < 0 || fetched == 0 || sel.range.is_null() {
        if let Ok(mut g) = es.probe.lock() {
            *g = out;
        }
        return S_OK;
    }

    // 1. Check InputScope (IS_PASSWORD / IS_NUMERIC_PIN / IS_ALPHANUMERIC_PIN / IS_PRIVATE)
    if (ctx_vtbl.get_app_property as usize) != 0 {
        let mut prop: *mut ITfReadOnlyProperty = ptr::null_mut();
        let hr_p = unsafe { (ctx_vtbl.get_app_property)(pic as *mut c_void, &GUID_PROP_INPUTSCOPE, &mut prop) };
        if hr_p >= 0 && !prop.is_null() {
            let mut var = VARIANT::empty();
            let hr_v = unsafe {
                ((*(*prop).lp_vtbl).get_value)(prop as *mut c_void, ec, sel.range, &mut var)
            };
            if hr_v >= 0
                && let Some(punk) = var.as_unknown()
                && !punk.is_null()
            {
                if let Ok(is_ptr) = unsafe { com_query_interface(punk, &IID_ITF_INPUT_SCOPE) } {
                    let is_obj = is_ptr as *mut ITfInputScope;
                    let mut scopes_ptr: *mut u32 = ptr::null_mut();
                    let mut scope_cnt: u32 = 0;
                    let hr_s = unsafe {
                        ((*(*is_obj).lp_vtbl).get_input_scopes)(
                            is_ptr,
                            &mut scopes_ptr,
                            &mut scope_cnt,
                        )
                    };
                    if hr_s >= 0 && !scopes_ptr.is_null() && scope_cnt > 0 {
                        let scopes = unsafe {
                            std::slice::from_raw_parts(scopes_ptr, scope_cnt as usize)
                        };
                        for &sc in scopes {
                            if matches!(sc, IS_PASSWORD | IS_NUMERIC_PIN | IS_ALPHANUMERIC_PIN) {
                                out.password = true;
                            }
                            if sc == IS_PRIVATE {
                                out.private = true;
                            }
                        }
                        unsafe {
                            com_task_mem_free(scopes_ptr as *mut c_void);
                        }
                    }
                    unsafe { com_release(is_ptr) };
                }
                unsafe { com_release(punk) };
            }
            unsafe { com_release(prop as *mut c_void) };
        }

        // 2. Check TSATTRID_Text_VerticalWriting
        let mut vw_prop: *mut ITfReadOnlyProperty = ptr::null_mut();
        let hr_vw = unsafe {
            (ctx_vtbl.get_app_property)(pic as *mut c_void, &TSATTRID_Text_VerticalWriting, &mut vw_prop)
        };
        if hr_vw >= 0 && !vw_prop.is_null() {
            let mut var = VARIANT::empty();
            let hr_v = unsafe {
                ((*(*vw_prop).lp_vtbl).get_value)(vw_prop as *mut c_void, ec, sel.range, &mut var)
            };
            if hr_v >= 0
                && let Some(v) = var.as_i4()
            {
                out.vertical = Some(v != 0);
            }
            unsafe { com_release(vw_prop as *mut c_void) };
        }
    }

    // 3. Check selected text (if readable)
    let r_vtbl = unsafe { &*(*sel.range).lp_vtbl };
    if (r_vtbl.get_text as usize) != 0 {
        let sel_text = unsafe { range_read_text(sel.range, ec, if es.read_selection_text { 256 } else { 1 }) };
        out.has_selection = !sel_text.is_empty();
        if es.read_selection_text {
            out.selected_text = sel_text;
        }
    }

    // 4. Optional surrounding text (up to 64 chars before, 32 chars after)
    if es.read_surrounding
        && (r_vtbl.clone_range as usize) != 0
        && (r_vtbl.shift_start as usize) != 0
        && (r_vtbl.get_text as usize) != 0
    {
        let mut before_range: *mut ITfRange = ptr::null_mut();
        if unsafe { (r_vtbl.clone_range)(sel.range as *mut c_void, &mut before_range) } >= 0
            && !before_range.is_null()
        {
            let br_vtbl = unsafe { &*(*before_range).lp_vtbl };
            let mut shifted: i32 = 0;
            unsafe {
                let _ = (br_vtbl.collapse)(before_range as *mut c_void, ec, TF_ANCHOR_START);
                let _ = (br_vtbl.shift_start)(
                    before_range as *mut c_void,
                    ec,
                    -64,
                    &mut shifted,
                    ptr::null(),
                );
            }
            out.before_text = unsafe { range_read_text(before_range, ec, 64) };
            unsafe { com_release(before_range as *mut c_void) };
        }
        if (r_vtbl.shift_end as usize) != 0 {
            let mut after_range: *mut ITfRange = ptr::null_mut();
            if unsafe { (r_vtbl.clone_range)(sel.range as *mut c_void, &mut after_range) } >= 0
                && !after_range.is_null()
            {
                let ar_vtbl = unsafe { &*(*after_range).lp_vtbl };
                let mut shifted: i32 = 0;
                unsafe {
                    let _ = (ar_vtbl.collapse)(after_range as *mut c_void, ec, TF_ANCHOR_END);
                    let _ = (ar_vtbl.shift_end)(
                        after_range as *mut c_void,
                        ec,
                        32,
                        &mut shifted,
                        ptr::null(),
                    );
                }
                out.after_text = unsafe { range_read_text(after_range, ec, 32) };
                unsafe { com_release(after_range as *mut c_void) };
            }
        }
    }

    unsafe { com_release(sel.range as *mut c_void) };
    if let Ok(mut g) = es.probe.lock() {
        *g = out;
    }
    S_OK
}

unsafe fn probe_context(
    pic: *mut ITfContext,
    tid: TfClientId,
    read_surrounding: bool,
    read_selection_text: bool,
) -> ContextProbe {
    let mut probe = ContextProbe::default();
    if pic.is_null() {
        return probe;
    }
    if unsafe { is_context_read_only(pic) } {
        probe.read_only = true;
        return probe;
    }
    if tid == TF_CLIENTID_NULL {
        return probe;
    }
    unsafe { com_add_ref(pic as *mut c_void) };
    let session = Box::into_raw(Box::new(HalfcutProbeEditSession {
        lp_vtbl: &PROBE_EDIT_SESSION_VTBL,
        ref_count: AtomicU32::new(1),
        context: pic,
        read_surrounding,
        read_selection_text,
        probe: Mutex::new(ContextProbe::default()),
    }));
    let mut hr_sess: HRESULT = S_OK;
    let hr = unsafe {
        ((*(*pic).lp_vtbl).request_edit_session)(
            pic as *mut c_void,
            tid,
            session as *mut c_void,
            TF_ES_SYNC | TF_ES_READ,
            &mut hr_sess,
        )
    };
    if hr >= 0 && hr_sess >= 0 {
        let es = unsafe { &*session };
        if let Ok(mut g) = es.probe.lock() {
            probe = std::mem::take(&mut *g);
        }
    }
    unsafe { probe_es_release(session as *mut c_void) };
    probe
}

unsafe fn request_reconvert_on_context(
    outer: *mut HalfcutTipService,
    pic: *mut ITfContext,
    tid: TfClientId,
    explicit_range: Option<*mut ITfRange>,
) -> HRESULT {
    let surface = if let Some(range) = explicit_range {
        #[repr(C)]
        struct ReadRangeSession {
            lp_vtbl: *const ITfEditSessionVtbl,
            ref_count: AtomicU32,
            range: *mut ITfRange,
            text: Mutex<String>,
        }
        unsafe extern "system" fn rr_qi(
            this: *mut c_void,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> HRESULT {
            if ppv.is_null() {
                return E_POINTER;
            }
            unsafe { *ppv = ptr::null_mut() };
            if this.is_null() || riid.is_null() {
                return E_POINTER;
            }
            let iid = unsafe { *riid };
            if iid == IID_IUNKNOWN || iid == IID_ITF_EDIT_SESSION {
                unsafe {
                    *ppv = this;
                    rr_add_ref(this);
                }
                S_OK
            } else {
                E_NOINTERFACE
            }
        }
        unsafe extern "system" fn rr_add_ref(this: *mut c_void) -> ULONG {
            unsafe { (*(this as *const ReadRangeSession)).ref_count.fetch_add(1, Ordering::Relaxed) + 1 }
        }
        unsafe extern "system" fn rr_release(this: *mut c_void) -> ULONG {
            let s = unsafe { &*(this as *const ReadRangeSession) };
            let prev = s.ref_count.fetch_sub(1, Ordering::Release);
            if prev == 1 {
                std::sync::atomic::fence(Ordering::Acquire);
                unsafe {
                    let b = Box::from_raw(this as *mut ReadRangeSession);
                    com_release(b.range as *mut c_void);
                }
            }
            prev.saturating_sub(1)
        }
        unsafe extern "system" fn rr_do(this: *mut c_void, ec: TfEditCookie) -> HRESULT {
            let s = unsafe { &*(this as *const ReadRangeSession) };
            let txt = unsafe { range_read_text(s.range, ec, 256) };
            if let Ok(mut g) = s.text.lock() {
                *g = txt;
            }
            S_OK
        }
        static RR_VTBL: ITfEditSessionVtbl = ITfEditSessionVtbl {
            base: IUnknownVtbl {
                query_interface: rr_qi,
                add_ref: rr_add_ref,
                release: rr_release,
            },
            do_edit_session: rr_do,
        };
        unsafe { com_add_ref(range as *mut c_void) };
        let sess = Box::into_raw(Box::new(ReadRangeSession {
            lp_vtbl: &RR_VTBL,
            ref_count: AtomicU32::new(1),
            range,
            text: Mutex::new(String::new()),
        }));
        let mut hr_sess: HRESULT = S_OK;
        let hr = unsafe {
            ((*(*pic).lp_vtbl).request_edit_session)(
                pic as *mut c_void,
                tid,
                sess as *mut c_void,
                TF_ES_SYNC | TF_ES_READ,
                &mut hr_sess,
            )
        };
        let txt = if hr >= 0 && hr_sess >= 0 {
            unsafe { &*sess }
                .text
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default()
        } else {
            String::new()
        };
        unsafe { rr_release(sess as *mut c_void) };
        txt
    } else {
        unsafe { probe_context(pic, tid, false, true) }.selected_text
    };
    if surface.is_empty() {
        return S_FALSE;
    }
    let svc = unsafe { &*outer };
    let (accepted, actions) = match svc.state.lock() {
        Ok(mut g) => g.controller.reconvert(&surface),
        Err(_) => return E_FAIL,
    };
    if !accepted || actions.is_empty() {
        return S_FALSE;
    }
    let session = unsafe { HalfcutEditSession::new_boxed(outer, pic, actions) };
    let mut hr_sess: HRESULT = S_OK;
    let hr = unsafe {
        ((*(*pic).lp_vtbl).request_edit_session)(
            pic as *mut c_void,
            tid,
            session as *mut c_void,
            TF_ES_ASYNCDONTCARE | TF_ES_READWRITE,
            &mut hr_sess,
        )
    };
    unsafe { com_release(session as *mut c_void) };
    if hr >= 0 { S_OK } else { hr }
}

unsafe extern "system" fn tip_activate(
    this: *mut c_void,
    ptim: *mut ITfThreadMgr,
    tid: TfClientId,
) -> HRESULT {
    unsafe { tip_activate_ex(this, ptim, tid, 0) }
}

#[cfg(target_os = "windows")]
fn register_display_attribute_atoms() -> DisplayAttrAtoms {
    let mut atoms = DisplayAttrAtoms::default();
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: DWORD,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> HRESULT;
    }
    const CLSCTX_INPROC_SERVER: DWORD = 0x1;
    let mut cat_ptr: *mut c_void = ptr::null_mut();
    let hr = unsafe {
        CoCreateInstance(
            &CLSID_TF_CATEGORY_MGR,
            ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_ITF_CATEGORY_MGR,
            &mut cat_ptr,
        )
    };
    if hr >= 0 && !cat_ptr.is_null() {
        let cat_mgr = cat_ptr as *mut ITfCategoryMgr;
        unsafe {
            let _ = ((*(*cat_mgr).lp_vtbl).register_guid)(
                cat_ptr,
                &GUID_HALFCUT_ATTR_INPUT,
                &mut atoms.input,
            );
            let _ = ((*(*cat_mgr).lp_vtbl).register_guid)(
                cat_ptr,
                &GUID_HALFCUT_ATTR_CONVERTED,
                &mut atoms.converted,
            );
            let _ = ((*(*cat_mgr).lp_vtbl).register_guid)(
                cat_ptr,
                &GUID_HALFCUT_ATTR_TARGET_CONVERTED,
                &mut atoms.target_converted,
            );
            com_release(cat_ptr);
        }
    }
    atoms
}

#[cfg(not(target_os = "windows"))]
fn register_display_attribute_atoms() -> DisplayAttrAtoms {
    DisplayAttrAtoms::default()
}

unsafe fn advise_compartment_sink(
    comp: *mut ITfCompartment,
    sink_ptr: *mut c_void,
) -> DWORD {
    if comp.is_null() {
        return TF_INVALID_COOKIE;
    }
    let mut cookie: DWORD = TF_INVALID_COOKIE;
    if let Ok(src_ptr) = unsafe { com_query_interface(comp as *mut c_void, &IID_ITF_SOURCE) } {
        let src = src_ptr as *mut ITfSource;
        let hr = unsafe {
            ((*(*src).lp_vtbl).advise_sink)(
                src_ptr,
                &IID_ITF_COMPARTMENT_EVENT_SINK,
                sink_ptr,
                &mut cookie,
            )
        };
        unsafe { com_release(src_ptr) };
        if hr >= 0 {
            return cookie;
        }
    }
    TF_INVALID_COOKIE
}

unsafe fn unadvise_and_release_compartment(comp: *mut ITfCompartment, cookie: DWORD) {
    if comp.is_null() {
        return;
    }
    if cookie != TF_INVALID_COOKIE
        && let Ok(src_ptr) = unsafe { com_query_interface(comp as *mut c_void, &IID_ITF_SOURCE) }
    {
        let src = src_ptr as *mut ITfSource;
        unsafe {
            let _ = ((*(*src).lp_vtbl).unadvise_sink)(src_ptr, cookie);
            com_release(src_ptr);
        }
    }
    unsafe { com_release(comp as *mut c_void) };
}

unsafe extern "system" fn tip_activate_ex(
    this: *mut c_void,
    ptim: *mut ITfThreadMgr,
    tid: TfClientId,
    dw_flags: DWORD,
) -> HRESULT {
    if this.is_null() || ptim.is_null() {
        return E_POINTER;
    }
    let outer = this as *mut HalfcutTipService;
    let dll_path = current_dll_path();
    ensure_daemon_running_async(dll_path.clone());
    crate::ui_host_client::ensure_ui_host_running_async(dll_path);

    let svc = unsafe { &*outer };
    let already_active = match svc.state.lock() {
        Ok(g) => !g.thread_mgr.is_null(),
        Err(_) => return E_FAIL,
    };
    if already_active {
        unsafe {
            let _ = tip_deactivate(this);
        }
    }

    let ui_element_only = (dw_flags & TF_TMAE_UIELEMENTENABLEDONLY) != 0;
    let attr_atoms = register_display_attribute_atoms();
    let exe_name = current_process_exe_name();

    // IMPORTANT: Never hold `svc.state.lock()` across MSCTF Advise / Compartment calls.
    unsafe {
        com_add_ref(ptim as *mut c_void);
    }

    let mut key_advised = false;
    if let Ok(ks_ptr) = unsafe { com_query_interface(ptim as *mut c_void, &IID_ITF_KEYSTROKE_MGR) }
    {
        let ks = ks_ptr as *mut ITfKeystrokeMgr;
        let hr = unsafe {
            ((*(*ks).lp_vtbl).advise_key_event_sink)(
                ks_ptr,
                tid,
                HalfcutTipService::key_sink_ptr(outer),
                1,
            )
        };
        if hr >= 0 {
            key_advised = true;
            for spec in PRESERVED_KEY_SPECS {
                let _ = unsafe {
                    ((*(*ks).lp_vtbl).preserve_key)(
                        ks_ptr,
                        tid,
                        &spec.guid,
                        &spec.prekey,
                        spec.desc.as_ptr(),
                        spec.desc.len() as ULONG,
                    )
                };
            }
        }
        unsafe {
            com_release(ks_ptr);
        }
    }

    let mut focus_cookie: DWORD = TF_INVALID_COOKIE;
    if let Ok(src_ptr) = unsafe { com_query_interface(ptim as *mut c_void, &IID_ITF_SOURCE) } {
        let src = src_ptr as *mut ITfSource;
        let mut cookie: DWORD = TF_INVALID_COOKIE;
        let hr = unsafe {
            ((*(*src).lp_vtbl).advise_sink)(
                src_ptr,
                &IID_ITF_THREAD_FOCUS_SINK,
                HalfcutTipService::focus_sink_ptr(outer),
                &mut cookie,
            )
        };
        unsafe {
            com_release(src_ptr);
        }
        if hr >= 0 {
            focus_cookie = cookie;
        }
    }

    // Subscribe to OPENCLOSE & INPUTMODE_CONVERSION compartments for taskbar A/あ sync.
    let mut openclose_comp: *mut ITfCompartment = ptr::null_mut();
    let mut convmode_comp: *mut ITfCompartment = ptr::null_mut();
    let mut openclose_cookie: DWORD = TF_INVALID_COOKIE;
    let mut convmode_cookie: DWORD = TF_INVALID_COOKIE;
    let mut existing_openclose: Option<bool> = None;
    if let Ok(cm_ptr) = unsafe { com_query_interface(ptim as *mut c_void, &IID_ITF_COMPARTMENT_MGR) }
    {
        let cm = cm_ptr as *mut ITfCompartmentMgr;
        if unsafe {
            ((*(*cm).lp_vtbl).get_compartment)(
                cm_ptr,
                &GUID_COMPARTMENT_KEYBOARD_OPENCLOSE,
                &mut openclose_comp,
            )
        } >= 0
            && !openclose_comp.is_null()
        {
            existing_openclose = unsafe { get_compartment_i4(openclose_comp) }.map(|v| v != 0);
            openclose_cookie = unsafe {
                advise_compartment_sink(
                    openclose_comp,
                    HalfcutTipService::comp_event_sink_ptr(outer),
                )
            };
        }
        if unsafe {
            ((*(*cm).lp_vtbl).get_compartment)(
                cm_ptr,
                &GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION,
                &mut convmode_comp,
            )
        } >= 0
            && !convmode_comp.is_null()
        {
            convmode_cookie = unsafe {
                advise_compartment_sink(
                    convmode_comp,
                    HalfcutTipService::comp_event_sink_ptr(outer),
                )
            };
        }
        unsafe { com_release(cm_ptr) };
    }

    let Ok(mut guard) = svc.state.lock() else {
        unsafe {
            unadvise_and_release_compartment(openclose_comp, openclose_cookie);
            unadvise_and_release_compartment(convmode_comp, convmode_cookie);
            com_release(ptim as *mut c_void);
        }
        return E_FAIL;
    };
    let initial_enabled = if let Some(ref exe) = exe_name
        && is_excluded_app(exe, &guard.controller.config().excluded_apps)
    {
        false
    } else if let Some(open) = existing_openclose {
        open
    } else {
        guard.controller.config().initial_ime_enabled
    };
    guard.controller.set_ime_enabled(initial_enabled);
    guard.thread_mgr = ptim;
    guard.tid = tid;
    guard.activate_flags = dw_flags;
    guard.ui_element_only = ui_element_only;
    guard.key_sink_advised = key_advised;
    guard.focus_sink_cookie = focus_cookie;
    guard.openclose_comp = openclose_comp;
    guard.openclose_cookie = openclose_cookie;
    guard.convmode_comp = convmode_comp;
    guard.convmode_cookie = convmode_cookie;
    if attr_atoms.input != TF_INVALID_GUIDATOM {
        guard.attr_atoms = attr_atoms;
    }
    if guard.ui_element.is_null() {
        guard.ui_element = HalfcutCandidateUiElement::new_boxed();
    }
    let forced_mode = guard.controller.active_forced_mode();
    drop(guard);

    if existing_openclose.is_none() {
        unsafe {
            sync_compartments_from_tip(
                svc,
                openclose_comp,
                convmode_comp,
                tid,
                initial_enabled,
                forced_mode,
            );
        }
    }

    S_OK
}

unsafe extern "system" fn tip_deactivate(this: *mut c_void) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    let outer = this as *mut HalfcutTipService;
    let svc = unsafe { &*outer };
    let Ok(mut guard) = svc.state.lock() else {
        return E_FAIL;
    };

    #[cfg(target_os = "windows")]
    let bridge = guard.ui_bridge.take();
    let pending_teach = guard.pending_teach.take();
    guard.ctrl_double_tap.reset();
    guard.last_popup_layout = None;

    let comp = std::mem::replace(&mut guard.composition, ptr::null_mut());
    let ptim = std::mem::replace(&mut guard.thread_mgr, ptr::null_mut());
    let tid = std::mem::replace(&mut guard.tid, TF_CLIENTID_NULL);
    guard.activate_flags = 0;
    guard.ui_element_only = false;
    let cookie = std::mem::replace(&mut guard.focus_sink_cookie, TF_INVALID_COOKIE);
    let key_advised = std::mem::replace(&mut guard.key_sink_advised, false);
    let openclose_comp = std::mem::replace(&mut guard.openclose_comp, ptr::null_mut());
    let openclose_cookie = std::mem::replace(&mut guard.openclose_cookie, TF_INVALID_COOKIE);
    let convmode_comp = std::mem::replace(&mut guard.convmode_comp, ptr::null_mut());
    let convmode_cookie = std::mem::replace(&mut guard.convmode_cookie, TF_INVALID_COOKIE);
    let ui_element_id = std::mem::replace(&mut guard.ui_element_id, TF_INVALID_UIELEMENTID);
    let ui_element = std::mem::replace(&mut guard.ui_element, ptr::null_mut());
    let _ = guard.controller.abort_local_only();
    drop(guard);
    drop(pending_teach);

    #[cfg(target_os = "windows")]
    if let Some(b) = bridge {
        b.hide_all();
        drop(b);
    }

    if !comp.is_null() {
        unsafe {
            com_release(comp as *mut c_void);
        }
    }

    if ui_element_id != TF_INVALID_UIELEMENTID
        && !ptim.is_null()
        && let Ok(uem_ptr) = unsafe { com_query_interface(ptim as *mut c_void, &IID_ITF_UI_ELEMENT_MGR) }
    {
        let uem = uem_ptr as *mut ITfUIElementMgr;
        unsafe {
            let _ = ((*(*uem).lp_vtbl).end_ui_element)(uem_ptr, ui_element_id);
            com_release(uem_ptr);
        }
    }
    if !ui_element.is_null() {
        unsafe {
            com_release(ui_element as *mut c_void);
        }
    }

    unsafe {
        unadvise_and_release_compartment(openclose_comp, openclose_cookie);
        unadvise_and_release_compartment(convmode_comp, convmode_cookie);
    }

    if !ptim.is_null() {
        if cookie != TF_INVALID_COOKIE
            && let Ok(src_ptr) =
                unsafe { com_query_interface(ptim as *mut c_void, &IID_ITF_SOURCE) }
        {
            let src = src_ptr as *mut ITfSource;
            unsafe {
                let _ = ((*(*src).lp_vtbl).unadvise_sink)(src_ptr, cookie);
                com_release(src_ptr);
            }
        }
        if key_advised
            && let Ok(ks_ptr) =
                unsafe { com_query_interface(ptim as *mut c_void, &IID_ITF_KEYSTROKE_MGR) }
        {
            let ks = ks_ptr as *mut ITfKeystrokeMgr;
            unsafe {
                for spec in PRESERVED_KEY_SPECS {
                    let _ = ((*(*ks).lp_vtbl).unpreserve_key)(ks_ptr, &spec.guid, &spec.prekey);
                }
                let _ = ((*(*ks).lp_vtbl).unadvise_key_event_sink)(ks_ptr, tid);
                com_release(ks_ptr);
            }
        }
        unsafe {
            com_release(ptim as *mut c_void);
        }
    }

    S_OK
}

unsafe extern "system" fn key_sink_on_set_focus(this: *mut c_void, f_foreground: BOOL) -> HRESULT {
    if f_foreground != 0 {
        return S_OK;
    }
    let outer = unsafe { HalfcutTipService::from_key_sink(this) };
    let svc = unsafe { &*outer };
    if let Ok(mut guard) = svc.state.lock() {
        if guard.pending_teach.is_none() {
            if guard.controller.is_composing() {
                let _ = guard.controller.on_set_focus(false);
            } else {
                let _ = guard.controller.abort_local_only();
            }
        }
        guard.last_popup_layout = None;
        #[cfg(target_os = "windows")]
        if let Some(ref b) = guard.ui_bridge {
            b.hide_candidates();
        }
    }
    S_OK
}

unsafe extern "system" fn key_sink_on_test_key_down(
    this: *mut c_void,
    pic: *mut ITfContext,
    wparam: WPARAM,
    lparam: LPARAM,
    pf_eaten: *mut BOOL,
) -> HRESULT {
    if pf_eaten.is_null() {
        return E_POINTER;
    }
    let outer = unsafe { HalfcutTipService::from_key_sink(this) };
    let svc = unsafe { &*outer };
    let vk = (wparam & 0xFFFF) as u16;
    let is_repeat = (lparam & (1 << 30)) != 0;
    let mods = query_keyboard_modifiers();
    // Never steal Windows shell shortcuts (Win+...).
    if mods.win {
        unsafe { *pf_eaten = 0 };
        return S_OK;
    }

    let tid = svc.state.lock().map(|g| g.tid).unwrap_or(TF_CLIENTID_NULL);
    let probe = unsafe { probe_context(pic, tid, false, false) };
    if probe.read_only || probe.password {
        unsafe { *pf_eaten = 0 };
        return S_OK;
    }

    let ch = translate_vk_to_ascii_char(vk, lparam, mods);
    let mut g = match svc.state.lock() {
        Ok(g) => g,
        Err(_) => {
            unsafe { *pf_eaten = 0 };
            return S_OK;
        }
    };
    g.controller.set_has_selection(probe.has_selection);
    if probe.private != g.controller.is_incognito() {
        g.controller.set_incognito(probe.private);
    }
    if let Some(vert) = probe.vertical {
        g.last_vertical = vert;
    }
    let composing = g.controller.is_composing();
    let teach_enabled = g.controller.config().ctrl_double_tap_teach;
    #[cfg(target_os = "windows")]
    let teach_blocked = !teach_enabled
        || g.pending_teach.is_some()
        || crate::teach_ui::win32_focus::is_current_process_ui_host();
    #[cfg(not(target_os = "windows"))]
    let teach_blocked = !teach_enabled || g.pending_teach.is_some();
    let eat = if g.ctrl_double_tap.on_test_key_down(
        vk,
        is_repeat,
        mods,
        composing,
        teach_blocked,
        std::time::Instant::now(),
    ) {
        true
    } else {
        g.controller.on_test_key_down_with_char(vk, mods, ch)
    };
    drop(g);
    unsafe {
        *pf_eaten = if eat { 1 } else { 0 };
    }
    S_OK
}

unsafe extern "system" fn key_sink_on_test_key_up(
    this: *mut c_void,
    _pic: *mut ITfContext,
    wparam: WPARAM,
    _lparam: LPARAM,
    pf_eaten: *mut BOOL,
) -> HRESULT {
    if pf_eaten.is_null() {
        return E_POINTER;
    }
    if !this.is_null() {
        let outer = unsafe { HalfcutTipService::from_key_sink(this) };
        let svc = unsafe { &*outer };
        let vk = (wparam & 0xFFFF) as u16;
        if let Ok(mut g) = svc.state.lock() {
            let composing = g.controller.is_composing();
            let teach_open = g.pending_teach.is_some();
            g.ctrl_double_tap
                .on_test_key_up(vk, composing, teach_open, std::time::Instant::now());
        }
    }
    unsafe {
        *pf_eaten = 0;
    }
    S_OK
}

unsafe fn resolve_top_context_from_thread_mgr(ptim: *mut ITfThreadMgr) -> *mut ITfContext {
    if ptim.is_null() {
        return ptr::null_mut();
    }
    let mut doc_mgr_raw: *mut c_void = ptr::null_mut();
    let hr_foc = unsafe { ((*(*ptim).lp_vtbl).get_focus)(ptim as *mut c_void, &mut doc_mgr_raw) };
    if hr_foc < 0 || doc_mgr_raw.is_null() {
        return ptr::null_mut();
    }
    let doc_mgr = doc_mgr_raw as *mut ITfDocumentMgr;
    let mut top_ctx: *mut ITfContext = ptr::null_mut();
    let hr_top = unsafe { ((*(*doc_mgr).lp_vtbl).get_top)(doc_mgr_raw, &mut top_ctx) };
    unsafe {
        com_release(doc_mgr_raw);
    }
    if hr_top >= 0 && !top_ctx.is_null() {
        top_ctx
    } else {
        ptr::null_mut()
    }
}

unsafe fn dispatch_key_down_with_mods(
    this: *mut c_void,
    pic: *mut ITfContext,
    vk: u16,
    lparam: LPARAM,
    mods: KeyModifiers,
    pf_eaten: *mut BOOL,
) -> HRESULT {
    if pf_eaten.is_null() {
        return E_POINTER;
    }
    if mods.win {
        unsafe { *pf_eaten = 0 };
        return S_OK;
    }

    let outer = unsafe { HalfcutTipService::from_key_sink(this) };
    let svc = unsafe { &*outer };
    let ch = translate_vk_to_ascii_char(vk, lparam, mods);

    let (tid, was_composing, can_undo, prev_enabled, prev_forced) = match svc.state.lock() {
        Ok(g) => (
            g.tid,
            g.controller.is_composing(),
            g.controller.can_undo_commit(),
            g.controller.is_ime_enabled(),
            g.controller.active_forced_mode(),
        ),
        Err(_) => {
            unsafe { *pf_eaten = 0 };
            return S_OK;
        }
    };

    let want_surrounding = !was_composing
        && ((vk == crate::key_mapper::VK_BACK && mods.ctrl && !mods.alt && !mods.shift && can_undo)
            || (!mods.ctrl && !mods.alt));
    let want_selection_text = !was_composing
        && vk == crate::key_mapper::VK_CONVERT
        && !mods.ctrl
        && !mods.alt;
    let probe = unsafe { probe_context(pic, tid, want_surrounding, want_selection_text) };
    if probe.read_only || probe.password {
        unsafe { *pf_eaten = 0 };
        return S_OK;
    }

    let (eat, actions, open_teach, tid, fallback_tm, sync_comp) = match svc.state.lock() {
        Ok(mut g) => {
            g.controller.set_has_selection(probe.has_selection);
            if probe.private != g.controller.is_incognito() {
                g.controller.set_incognito(probe.private);
            }
            if let Some(vert) = probe.vertical {
                g.last_vertical = vert;
            }

            let teach_enabled = g.controller.config().ctrl_double_tap_teach;
            #[cfg(target_os = "windows")]
            let teach_allowed =
                teach_enabled && !crate::teach_ui::win32_focus::is_current_process_ui_host();
            #[cfg(not(target_os = "windows"))]
            let teach_allowed = teach_enabled;

            let mut did_special = false;
            let mut result_eat = false;
            let mut result_actions = Vec::new();
            let mut result_open_teach = None;

            if teach_allowed
                && g.pending_teach.is_none()
                && g.ctrl_double_tap
                    .consume_armed_on_key_down(vk, std::time::Instant::now())
                && let Some((snap, act)) = g.controller.begin_teach_popup()
            {
                did_special = true;
                result_eat = true;
                result_actions = act;
                result_open_teach = Some(snap);
            } else if !was_composing
                && vk == crate::key_mapper::VK_CONVERT
                && !mods.ctrl
                && !mods.alt
                && probe.has_selection
                && !probe.selected_text.is_empty()
            {
                did_special = true;
                let (e, a) = g.controller.reconvert(&probe.selected_text);
                result_eat = e;
                result_actions = a;
            } else if !was_composing
                && vk == crate::key_mapper::VK_BACK
                && mods.ctrl
                && !mods.alt
                && !mods.shift
                && g.controller.can_undo_commit()
            {
                did_special = true;
                let expected = g.controller.last_committed_text().to_owned();
                if !probe.before_text.is_empty() && !probe.before_text.ends_with(&expected) {
                    g.controller.clear_last_committed();
                    result_eat = false;
                } else {
                    let (e, a) = g.controller.perform_undo_commit();
                    result_eat = e;
                    result_actions = a;
                }
            }

            if !did_special {
                // Send surrounding text right before starting a new composition.
                if !was_composing
                    && g.controller.is_ime_enabled()
                    && !mods.ctrl
                    && !mods.alt
                    && (!probe.before_text.is_empty() || !probe.after_text.is_empty())
                    && g.controller.on_test_key_down_with_char(vk, mods, ch)
                {
                    g.controller
                        .send_surrounding_text(probe.before_text.clone(), probe.after_text.clone());
                }
                let (e, a) = g.controller.on_key_down_with_char(vk, mods, ch);
                result_eat = e;
                result_actions = a;
            }

            let tm = if (result_open_teach.is_some()
                || (pic.is_null() && !result_actions.is_empty()))
                && !g.thread_mgr.is_null()
            {
                unsafe {
                    com_add_ref(g.thread_mgr as *mut c_void);
                }
                g.thread_mgr
            } else {
                ptr::null_mut()
            };

            let new_enabled = g.controller.is_ime_enabled();
            let new_forced = g.controller.active_forced_mode();
            let sync_comp = if new_enabled != prev_enabled || new_forced != prev_forced {
                if !g.openclose_comp.is_null() {
                    unsafe { com_add_ref(g.openclose_comp as *mut c_void) };
                }
                if !g.convmode_comp.is_null() {
                    unsafe { com_add_ref(g.convmode_comp as *mut c_void) };
                }
                Some((g.openclose_comp, g.convmode_comp, new_enabled, new_forced))
            } else {
                None
            };

            (result_eat, result_actions, result_open_teach, g.tid, tm, sync_comp)
        }
        Err(_) => (false, Vec::new(), None, TF_CLIENTID_NULL, ptr::null_mut(), None),
    };

    if let Some((oc, cm, enabled, forced)) = sync_comp {
        unsafe {
            sync_compartments_from_tip(svc, oc, cm, tid, enabled, forced);
            if !oc.is_null() {
                com_release(oc as *mut c_void);
            }
            if !cm.is_null() {
                com_release(cm as *mut c_void);
            }
        }
    }

    unsafe {
        *pf_eaten = if eat { 1 } else { 0 };
    }

    if !actions.is_empty() || open_teach.is_some() {
        let mut owned_ctx: *mut ITfContext = ptr::null_mut();
        let target_pic = if !pic.is_null() {
            pic
        } else {
            owned_ctx = unsafe { resolve_top_context_from_thread_mgr(fallback_tm) };
            owned_ctx
        };

        if let Some(ref snap) = open_teach
            && let Ok(mut g) = svc.state.lock()
        {
            if !target_pic.is_null() {
                unsafe {
                    com_add_ref(target_pic as *mut c_void);
                }
            }
            #[cfg(target_os = "windows")]
            let (host_focus_hwnd, host_fg_hwnd) =
                crate::teach_ui::win32_focus::query_focus_and_foreground_hwnds();
            g.pending_teach = Some(PendingTeachContext {
                snapshot: snap.clone(),
                host_pic: target_pic,
                #[cfg(target_os = "windows")]
                host_focus_hwnd,
                #[cfg(target_os = "windows")]
                host_fg_hwnd,
            });
        }

        if !target_pic.is_null() {
            let session = if open_teach.is_some() {
                unsafe { HalfcutEditSession::new_boxed_teach_open(outer, target_pic, actions) }
            } else {
                unsafe { HalfcutEditSession::new_boxed(outer, target_pic, actions) }
            };
            let mut hr_session: HRESULT = S_OK;
            unsafe {
                let _ = ((*(*target_pic).lp_vtbl).request_edit_session)(
                    target_pic as *mut c_void,
                    tid,
                    session as *mut c_void,
                    TF_ES_ASYNCDONTCARE | TF_ES_READWRITE,
                    &mut hr_session,
                );
                com_release(session as *mut c_void);
            }
        } else if open_teach.is_some() {
            #[cfg(target_os = "windows")]
            unsafe {
                open_winui_teach_popup_now(outer);
            }
        }
        if !owned_ctx.is_null() {
            unsafe {
                com_release(owned_ctx as *mut c_void);
            }
        }
    }
    if !fallback_tm.is_null() {
        unsafe {
            com_release(fallback_tm as *mut c_void);
        }
    }

    S_OK
}

unsafe extern "system" fn key_sink_on_key_down(
    this: *mut c_void,
    pic: *mut ITfContext,
    wparam: WPARAM,
    lparam: LPARAM,
    pf_eaten: *mut BOOL,
) -> HRESULT {
    let vk = (wparam & 0xFFFF) as u16;
    let mods = query_keyboard_modifiers();
    unsafe { dispatch_key_down_with_mods(this, pic, vk, lparam, mods, pf_eaten) }
}

unsafe extern "system" fn key_sink_on_key_up(
    _this: *mut c_void,
    _pic: *mut ITfContext,
    _wparam: WPARAM,
    _lparam: LPARAM,
    pf_eaten: *mut BOOL,
) -> HRESULT {
    if pf_eaten.is_null() {
        return E_POINTER;
    }
    unsafe {
        *pf_eaten = 0;
    }
    S_OK
}

#[cfg(target_os = "windows")]
fn forward_unhandled_f10_syskeydown() {
    use crate::key_mapper::{VK_F10, VK_MENU};
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetFocus() -> *mut c_void;
        fn GetKeyState(n_virt_key: i32) -> i16;
        fn MapVirtualKeyW(u_code: u32, u_map_type: u32) -> u32;
        fn PostMessageW(h_wnd: *mut c_void, msg: u32, w_param: WPARAM, l_param: LPARAM) -> BOOL;
    }
    const WM_SYSKEYDOWN: u32 = 0x0104;
    let hwnd = unsafe { GetFocus() };
    if !hwnd.is_null() {
        let alt_down = usize::from(unsafe { GetKeyState(VK_MENU as i32) } < 0);
        let scan = unsafe { MapVirtualKeyW(VK_F10 as u32, 0) } as usize;
        let lparam = ((alt_down << 29) | (scan << 16) | 1) as LPARAM;
        unsafe {
            let _ = PostMessageW(hwnd, WM_SYSKEYDOWN, VK_F10 as WPARAM, lparam);
        }
    }
}

unsafe extern "system" fn key_sink_on_preserved_key(
    this: *mut c_void,
    pic: *mut ITfContext,
    rguid: *const Guid,
    pf_eaten: *mut BOOL,
) -> HRESULT {
    if pf_eaten.is_null() {
        return E_POINTER;
    }
    unsafe {
        *pf_eaten = 0;
    }
    if this.is_null() || rguid.is_null() {
        return E_POINTER;
    }
    let guid = unsafe { *rguid };
    let (vk, mods) = if guid == GUID_PRESERVED_KEY_F6 {
        (crate::key_mapper::VK_F6, KeyModifiers::none())
    } else if guid == GUID_PRESERVED_KEY_SHIFT_F6 {
        (crate::key_mapper::VK_F6, KeyModifiers::shift())
    } else if guid == GUID_PRESERVED_KEY_F7 {
        (crate::key_mapper::VK_F7, KeyModifiers::none())
    } else if guid == GUID_PRESERVED_KEY_SHIFT_F7 {
        (crate::key_mapper::VK_F7, KeyModifiers::shift())
    } else if guid == GUID_PRESERVED_KEY_F8 {
        (crate::key_mapper::VK_F8, KeyModifiers::none())
    } else if guid == GUID_PRESERVED_KEY_SHIFT_F8 {
        (crate::key_mapper::VK_F8, KeyModifiers::shift())
    } else if guid == GUID_PRESERVED_KEY_F9 {
        (crate::key_mapper::VK_F9, KeyModifiers::none())
    } else if guid == GUID_PRESERVED_KEY_SHIFT_F9 {
        (crate::key_mapper::VK_F9, KeyModifiers::shift())
    } else if guid == GUID_PRESERVED_KEY_F10 {
        (crate::key_mapper::VK_F10, KeyModifiers::none())
    } else if guid == GUID_PRESERVED_KEY_SHIFT_F10 {
        (crate::key_mapper::VK_F10, KeyModifiers::shift())
    } else if guid == GUID_PRESERVED_KEY_F11 {
        (crate::key_mapper::VK_F11, KeyModifiers::none())
    } else if guid == GUID_PRESERVED_KEY_ALT_TILDE {
        (crate::key_mapper::VK_OEM_3, KeyModifiers::alt())
    } else if guid == GUID_PRESERVED_KEY_KANJI {
        (crate::key_mapper::VK_KANJI, KeyModifiers::none())
    } else {
        return S_OK;
    };

    let hr = unsafe { dispatch_key_down_with_mods(this, pic, vk, 0, mods, pf_eaten) };

    #[cfg(target_os = "windows")]
    if unsafe { *pf_eaten } == 0 && vk == crate::key_mapper::VK_F10 {
        forward_unhandled_f10_syskeydown();
    }
    hr
}

unsafe extern "system" fn focus_sink_on_set(_this: *mut c_void) -> HRESULT {
    S_OK
}

unsafe extern "system" fn focus_sink_on_kill(this: *mut c_void) -> HRESULT {
    let outer = unsafe { HalfcutTipService::from_focus_sink(this) };
    let svc = unsafe { &*outer };
    if let Ok(mut guard) = svc.state.lock() {
        guard.ctrl_double_tap.reset();
        // When out-of-process WinUI 3 TeachWindow (`halfcut_ui_host.exe`) takes foreground focus,
        // MSCTF fires `OnKillThreadFocus` on the target application's STA thread; keep
        // `pending_teach` alive until `halfcut_ui_host.exe` emits Submit / Cancel / Dismiss!
        if guard.pending_teach.is_none() {
            if guard.controller.is_composing() {
                let _ = guard.controller.on_set_focus(false);
            } else {
                let _ = guard.controller.abort_local_only();
            }
        }
        guard.last_popup_layout = None;
        #[cfg(target_os = "windows")]
        if let Some(ref b) = guard.ui_bridge {
            b.hide_candidates();
        }
    }
    S_OK
}

unsafe extern "system" fn comp_sink_on_terminated(
    this: *mut c_void,
    _ec_write: TfEditCookie,
    _p_composition: *mut ITfComposition,
) -> HRESULT {
    let outer = unsafe { HalfcutTipService::from_comp_sink(this) };
    let svc = unsafe { &*outer };
    let mut comp_to_release: *mut ITfComposition = ptr::null_mut();
    if let Ok(mut guard) = svc.state.lock() {
        comp_to_release = std::mem::replace(&mut guard.composition, ptr::null_mut());
        if guard.pending_teach.is_none() {
            if guard.controller.is_composing() {
                let _ = guard.controller.on_set_focus(false);
            } else {
                let _ = guard.controller.abort_local_only();
            }
        }
        guard.last_popup_layout = None;
        #[cfg(target_os = "windows")]
        if let Some(ref b) = guard.ui_bridge {
            b.hide_candidates();
        }
    }
    if !comp_to_release.is_null() {
        unsafe {
            com_release(comp_to_release as *mut c_void);
        }
    }
    S_OK
}

// ============================================================================
// ITfEditSession implementation (`HalfcutEditSession`)
// ============================================================================

#[repr(C)]
pub struct HalfcutEditSession {
    lp_vtbl: *const ITfEditSessionVtbl,
    ref_count: AtomicU32,
    tip: *mut HalfcutTipService,
    context: *mut ITfContext,
    actions: Mutex<Vec<TsfEditAction>>,
    open_teach_after: bool,
    commit_ack: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

static EDIT_SESSION_VTBL: ITfEditSessionVtbl = ITfEditSessionVtbl {
    base: IUnknownVtbl {
        query_interface: edit_session_qi,
        add_ref: edit_session_add_ref,
        release: edit_session_release,
    },
    do_edit_session: edit_session_do,
};

impl HalfcutEditSession {
    /// Allocates a new heap-backed COM `ITfEditSession` retaining strong references to `tip` and `context`.
    ///
    /// # Safety
    /// `tip` must point to a live `HalfcutTipService` allocation and `context` must be a valid COM `ITfContext` pointer.
    pub unsafe fn new_boxed(
        tip: *mut HalfcutTipService,
        context: *mut ITfContext,
        actions: Vec<TsfEditAction>,
    ) -> *mut Self {
        unsafe {
            HalfcutTipService::add_ref_outer(tip);
            com_add_ref(context as *mut c_void);
        }
        Box::into_raw(Box::new(Self {
            lp_vtbl: &EDIT_SESSION_VTBL,
            ref_count: AtomicU32::new(1),
            tip,
            context,
            actions: Mutex::new(actions),
            open_teach_after: false,
            commit_ack: None,
        }))
    }

    pub(crate) unsafe fn new_boxed_teach_open(
        tip: *mut HalfcutTipService,
        context: *mut ITfContext,
        actions: Vec<TsfEditAction>,
    ) -> *mut Self {
        unsafe {
            HalfcutTipService::add_ref_outer(tip);
            com_add_ref(context as *mut c_void);
        }
        Box::into_raw(Box::new(Self {
            lp_vtbl: &EDIT_SESSION_VTBL,
            ref_count: AtomicU32::new(1),
            tip,
            context,
            actions: Mutex::new(actions),
            open_teach_after: true,
            commit_ack: None,
        }))
    }

    #[cfg(target_os = "windows")]
    pub(crate) unsafe fn new_boxed_with_commit_ack(
        tip: *mut HalfcutTipService,
        context: *mut ITfContext,
        actions: Vec<TsfEditAction>,
        ack: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> *mut Self {
        unsafe {
            HalfcutTipService::add_ref_outer(tip);
            com_add_ref(context as *mut c_void);
        }
        Box::into_raw(Box::new(Self {
            lp_vtbl: &EDIT_SESSION_VTBL,
            ref_count: AtomicU32::new(1),
            tip,
            context,
            actions: Mutex::new(actions),
            open_teach_after: false,
            commit_ack: Some(ack),
        }))
    }
}

unsafe extern "system" fn edit_session_qi(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe {
        *ppv = ptr::null_mut();
    }
    if this.is_null() || riid.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { *riid };
    if iid == IID_IUNKNOWN || iid == IID_ITF_EDIT_SESSION {
        unsafe {
            *ppv = this;
            edit_session_add_ref(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn edit_session_add_ref(this: *mut c_void) -> ULONG {
    let es = unsafe { &*(this as *const HalfcutEditSession) };
    es.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn edit_session_release(this: *mut c_void) -> ULONG {
    let es = unsafe { &*(this as *const HalfcutEditSession) };
    let prev = es.ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        unsafe {
            let boxed = Box::from_raw(this as *mut HalfcutEditSession);
            com_release(boxed.context as *mut c_void);
            HalfcutTipService::release_outer(boxed.tip);
        }
    }
    prev.saturating_sub(1)
}

unsafe fn start_tsf_composition_if_needed(
    tip: *mut HalfcutTipService,
    pic: *mut ITfContext,
    ec: TfEditCookie,
    active_comp: &mut *mut ITfComposition,
) {
    if !(*active_comp).is_null() {
        return;
    }
    let Ok(ias_ptr) =
        (unsafe { com_query_interface(pic as *mut c_void, &IID_ITF_INSERT_AT_SELECTION) })
    else {
        return;
    };
    let ias = ias_ptr as *mut ITfInsertAtSelection;
    let mut range: *mut ITfRange = ptr::null_mut();
    let hr_ins = unsafe {
        ((*(*ias).lp_vtbl).insert_text_at_selection)(
            ias_ptr,
            ec,
            TF_IAS_QUERYONLY,
            ptr::null(),
            0,
            &mut range,
        )
    };
    unsafe {
        com_release(ias_ptr);
    }
    if hr_ins < 0 || range.is_null() {
        return;
    }

    if let Ok(cc_ptr) =
        unsafe { com_query_interface(pic as *mut c_void, &IID_ITF_CONTEXT_COMPOSITION) }
    {
        let cc = cc_ptr as *mut ITfContextComposition;
        let mut comp: *mut ITfComposition = ptr::null_mut();
        let hr_comp = unsafe {
            ((*(*cc).lp_vtbl).start_composition)(
                cc_ptr,
                ec,
                range,
                HalfcutTipService::comp_sink_ptr(tip),
                &mut comp,
            )
        };
        unsafe {
            com_release(cc_ptr);
        }
        if hr_comp >= 0 && !comp.is_null() {
            *active_comp = comp;
        }
    }
    unsafe {
        com_release(range as *mut c_void);
    }
}

fn char_offset_to_utf16(text: &str, char_offset: usize) -> usize {
    text.chars().take(char_offset).map(|c| c.len_utf16()).sum()
}

unsafe fn set_range_text_and_move_caret(
    pic: *mut ITfContext,
    ec: TfEditCookie,
    range: *mut ITfRange,
    text: &str,
    selection_range: TextRange,
    out_caret_rect: &mut ScreenRect,
    out_vertical: &mut Option<bool>,
) {
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let total_utf16 = utf16.len();
    let ptr_w = if utf16.is_empty() {
        ptr::null()
    } else {
        utf16.as_ptr()
    };
    unsafe {
        let _ =
            ((*(*range).lp_vtbl).set_text)(range as *mut c_void, ec, 0, ptr_w, total_utf16 as i32);
    }

    // Query composition range screen coordinates from ITfContextView::GetTextExt.
    let mut view: *mut ITfContextView = ptr::null_mut();
    if unsafe { ((*(*pic).lp_vtbl).get_active_view)(pic as *mut c_void, &mut view) } >= 0
        && !view.is_null()
    {
        let mut rc = TsfRect::default();
        let mut clipped: BOOL = 0;
        if unsafe {
            ((*(*view).lp_vtbl).get_text_ext)(view as *mut c_void, ec, range, &mut rc, &mut clipped)
        } >= 0
            && (rc.right > rc.left || rc.bottom > rc.top)
        {
            *out_caret_rect = ScreenRect::new(rc.left, rc.top, rc.right, rc.bottom);
        }
        unsafe {
            com_release(view as *mut c_void);
        }
    }

    // Clone & position TSF selection at the exact UTF-16 offset derived from `selection_range`.
    let start_u16 = char_offset_to_utf16(text, selection_range.start).min(total_utf16) as i32;
    let end_u16 = char_offset_to_utf16(text, selection_range.end)
        .min(total_utf16)
        .max(start_u16 as usize) as i32;

    let mut sel_range: *mut ITfRange = ptr::null_mut();
    if unsafe { ((*(*range).lp_vtbl).clone_range)(range as *mut c_void, &mut sel_range) } >= 0
        && !sel_range.is_null()
    {
        let sr_vtbl = unsafe { &*(*sel_range).lp_vtbl };
        if start_u16 >= total_utf16 as i32 && end_u16 >= total_utf16 as i32 {
            unsafe {
                let _ = (sr_vtbl.collapse)(sel_range as *mut c_void, ec, TF_ANCHOR_END);
            }
        } else {
            unsafe {
                let _ = (sr_vtbl.collapse)(sel_range as *mut c_void, ec, TF_ANCHOR_START);
                if (sr_vtbl.shift_end as usize) != 0 && end_u16 > 0 {
                    let mut shifted: i32 = 0;
                    let _ = (sr_vtbl.shift_end)(
                        sel_range as *mut c_void,
                        ec,
                        end_u16,
                        &mut shifted,
                        ptr::null(),
                    );
                }
                if (sr_vtbl.shift_start as usize) != 0 && start_u16 > 0 {
                    let mut shifted: i32 = 0;
                    let _ = (sr_vtbl.shift_start)(
                        sel_range as *mut c_void,
                        ec,
                        start_u16,
                        &mut shifted,
                        ptr::null(),
                    );
                }
            }
        }
        // Detect vertical writing from collapsed caret aspect ratio when not already determined.
        if out_vertical.is_none() && start_u16 == end_u16 {
            let mut v2: *mut ITfContextView = ptr::null_mut();
            if unsafe { ((*(*pic).lp_vtbl).get_active_view)(pic as *mut c_void, &mut v2) } >= 0
                && !v2.is_null()
            {
                let mut crc = TsfRect::default();
                let mut clipped: BOOL = 0;
                if unsafe {
                    ((*(*v2).lp_vtbl).get_text_ext)(
                        v2 as *mut c_void,
                        ec,
                        sel_range,
                        &mut crc,
                        &mut clipped,
                    )
                } >= 0
                {
                    let rect = ScreenRect::new(crc.left, crc.top, crc.right, crc.bottom);
                    // Only infer from a genuine thin caret rect (one side <= 6px).
                    if rect.width() > 0
                        && rect.height() > 0
                        && (rect.width() <= 6 || rect.height() <= 6)
                    {
                        *out_vertical = Some(is_vertical_caret_rect(rect));
                    }
                }
                unsafe { com_release(v2 as *mut c_void) };
            }
        }
        unsafe {
            let sel = TF_SELECTION {
                range: sel_range,
                style: TF_SELECTIONSTYLE {
                    ase: if start_u16 == end_u16 {
                        TF_AE_NONE
                    } else {
                        TF_AE_END
                    },
                    fInterimChar: 0,
                },
            };
            let _ = ((*(*pic).lp_vtbl).set_selection)(pic as *mut c_void, ec, 1, &sel);
            com_release(sel_range as *mut c_void);
        }
    }
}

unsafe fn apply_display_attributes(
    pic: *mut ITfContext,
    ec: TfEditCookie,
    range: *mut ITfRange,
    atoms: DisplayAttrAtoms,
    segments: &[WireSegment],
    focused_segment: u16,
) {
    if pic.is_null() || range.is_null() {
        return;
    }
    if atoms.input == TF_INVALID_GUIDATOM
        && atoms.converted == TF_INVALID_GUIDATOM
        && atoms.target_converted == TF_INVALID_GUIDATOM
    {
        return;
    }
    let ctx_vtbl = unsafe { &*(*pic).lp_vtbl };
    if (ctx_vtbl.get_property as usize) == 0 {
        return;
    }
    let mut prop: *mut ITfProperty = ptr::null_mut();
    let hr = unsafe { (ctx_vtbl.get_property)(pic as *mut c_void, &GUID_PROP_ATTRIBUTE, &mut prop) };
    if hr < 0 || prop.is_null() {
        return;
    }
    let prop_vtbl = unsafe { &*(*prop).lp_vtbl };

    if segments.is_empty() {
        if atoms.input != TF_INVALID_GUIDATOM {
            let var = VARIANT::from_i4(atoms.input as i32);
            unsafe {
                let _ = (prop_vtbl.set_value)(prop as *mut c_void, ec, range, &var);
            }
        }
    } else {
        let mut cursor_u16: i32 = 0;
        let r_vtbl = unsafe { &*(*range).lp_vtbl };
        if (r_vtbl.clone_range as usize) != 0 && (r_vtbl.shift_end as usize) != 0 {
            for (idx, seg) in segments.iter().enumerate() {
                let seg_len_u16 = seg.display.encode_utf16().count() as i32;
                if seg_len_u16 <= 0 {
                    continue;
                }
                let atom = if idx == focused_segment as usize {
                    atoms.target_converted
                } else {
                    atoms.converted
                };
                if atom != TF_INVALID_GUIDATOM {
                    let mut seg_range: *mut ITfRange = ptr::null_mut();
                    if unsafe { (r_vtbl.clone_range)(range as *mut c_void, &mut seg_range) } >= 0
                        && !seg_range.is_null()
                    {
                        let sr_vtbl = unsafe { &*(*seg_range).lp_vtbl };
                        let mut shifted: i32 = 0;
                        unsafe {
                            let _ = (sr_vtbl.collapse)(
                                seg_range as *mut c_void,
                                ec,
                                TF_ANCHOR_START,
                            );
                            if cursor_u16 > 0 && (sr_vtbl.shift_start as usize) != 0 {
                                let _ = (sr_vtbl.shift_start)(
                                    seg_range as *mut c_void,
                                    ec,
                                    cursor_u16,
                                    &mut shifted,
                                    ptr::null(),
                                );
                            }
                            let _ = (sr_vtbl.shift_end)(
                                seg_range as *mut c_void,
                                ec,
                                cursor_u16 + seg_len_u16,
                                &mut shifted,
                                ptr::null(),
                            );
                            let var = VARIANT::from_i4(atom as i32);
                            let _ =
                                (prop_vtbl.set_value)(prop as *mut c_void, ec, seg_range, &var);
                            com_release(seg_range as *mut c_void);
                        }
                    }
                }
                cursor_u16 += seg_len_u16;
            }
        }
    }
    unsafe { com_release(prop as *mut c_void) };
}

unsafe fn delete_before_caret_if_matches(
    pic: *mut ITfContext,
    ec: TfEditCookie,
    expected_text: &str,
) {
    if pic.is_null() || expected_text.is_empty() {
        return;
    }
    let ctx_vtbl = unsafe { &*(*pic).lp_vtbl };
    if (ctx_vtbl.get_selection as usize) == 0 {
        return;
    }
    let mut sel = TF_SELECTION {
        range: ptr::null_mut(),
        style: TF_SELECTIONSTYLE {
            ase: TF_AE_NONE,
            fInterimChar: 0,
        },
    };
    let mut fetched: ULONG = 0;
    if unsafe {
        (ctx_vtbl.get_selection)(pic as *mut c_void, ec, TF_DEFAULT_SELECTION, 1, &mut sel, &mut fetched)
    } < 0
        || fetched == 0
        || sel.range.is_null()
    {
        return;
    }
    let r_vtbl = unsafe { &*(*sel.range).lp_vtbl };
    if (r_vtbl.shift_start as usize) != 0 && (r_vtbl.get_text as usize) != 0 {
        let len_u16 = expected_text.encode_utf16().count();
        let mut shifted: i32 = 0;
        unsafe {
            let _ = (r_vtbl.collapse)(sel.range as *mut c_void, ec, TF_ANCHOR_START);
            let _ = (r_vtbl.shift_start)(
                sel.range as *mut c_void,
                ec,
                -(len_u16 as i32),
                &mut shifted,
                ptr::null(),
            );
        }
        let found = unsafe { range_read_text(sel.range, ec, len_u16) };
        if found == expected_text {
            unsafe {
                let _ = (r_vtbl.set_text)(sel.range as *mut c_void, ec, 0, ptr::null(), 0);
            }
        }
    }
    unsafe { com_release(sel.range as *mut c_void) };
}

unsafe extern "system" fn edit_session_do(this: *mut c_void, ec: TfEditCookie) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    let es = unsafe { &*(this as *const HalfcutEditSession) };
    let actions = match es.actions.lock() {
        Ok(mut g) => std::mem::take(&mut *g),
        Err(_) => return E_FAIL,
    };
    let svc = unsafe { &*es.tip };

    // Take `composition` and copy `last_caret_rect`, then immediately drop `svc.state.lock()`
    // before issuing ANY TSF COM or Win32 window calls (`StartComposition`, `EndComposition`,
    // `SetText`, `CreateWindowExW`, `SetWindowPos`, `ShowWindow`), which can synchronously
    // re-enter our TSF sinks on the same thread.
    let (
        mut active_comp,
        mut caret_rect,
        last_vertical,
        attr_atoms,
        ctrl_composing,
        ctrl_selecting,
        forced_mode,
        had_last_popup,
        ui_element_only,
        mut host_allows_ui,
        mut ui_element_id,
        ui_element,
        ptim_for_ui,
    ) = match svc.state.lock() {
        Ok(mut guard) => {
            if !guard.ui_element.is_null() {
                unsafe { com_add_ref(guard.ui_element as *mut c_void) };
            }
            if !guard.thread_mgr.is_null() {
                unsafe { com_add_ref(guard.thread_mgr as *mut c_void) };
            }
            (
                std::mem::replace(&mut guard.composition, ptr::null_mut()),
                guard.last_caret_rect,
                guard.last_vertical,
                guard.attr_atoms,
                guard.controller.is_composing(),
                guard.controller.is_selecting(),
                guard.controller.active_forced_mode(),
                guard.last_popup_layout.is_some(),
                guard.ui_element_only,
                guard.host_allows_ui,
                guard.ui_element_id,
                guard.ui_element,
                guard.thread_mgr,
            )
        }
        Err(_) => return E_FAIL,
    };

    let mut popup_change: Option<Option<CandidatePopupLayout>> = None;
    let mut detected_vertical: Option<bool> = None;

    for action in actions {
        match action {
            TsfEditAction::StartComposition => unsafe {
                start_tsf_composition_if_needed(es.tip, es.context, ec, &mut active_comp);
            },
            TsfEditAction::DeleteBeforeCaretIfMatches { expected_text } => unsafe {
                delete_before_caret_if_matches(es.context, ec, &expected_text);
            },
            TsfEditAction::UpdateCompositionText {
                text,
                selection_range,
                segments,
                focused_segment,
            } => unsafe {
                start_tsf_composition_if_needed(es.tip, es.context, ec, &mut active_comp);
                if !active_comp.is_null() {
                    let mut range: *mut ITfRange = ptr::null_mut();
                    if ((*(*active_comp).lp_vtbl).get_range)(active_comp as *mut c_void, &mut range)
                        >= 0
                        && !range.is_null()
                    {
                        set_range_text_and_move_caret(
                            es.context,
                            ec,
                            range,
                            &text,
                            selection_range,
                            &mut caret_rect,
                            &mut detected_vertical,
                        );
                        apply_display_attributes(
                            es.context,
                            ec,
                            range,
                            attr_atoms,
                            &segments,
                            focused_segment,
                        );
                        com_release(range as *mut c_void);
                    }
                }
            },
            TsfEditAction::EndCompositionCommit { text } => unsafe {
                let mut wrote_ok = false;
                let end_pos = text.chars().count();
                let end_sel = TextRange {
                    start: end_pos,
                    end: end_pos,
                };
                if !active_comp.is_null() {
                    let comp = active_comp;
                    active_comp = ptr::null_mut();
                    let mut range: *mut ITfRange = ptr::null_mut();
                    if ((*(*comp).lp_vtbl).get_range)(comp as *mut c_void, &mut range) >= 0
                        && !range.is_null()
                    {
                        set_range_text_and_move_caret(
                            es.context,
                            ec,
                            range,
                            &text,
                            end_sel,
                            &mut caret_rect,
                            &mut detected_vertical,
                        );
                        wrote_ok = true;
                        com_release(range as *mut c_void);
                    }
                    let _ = ((*(*comp).lp_vtbl).end_composition)(comp as *mut c_void, ec);
                    com_release(comp as *mut c_void);
                } else if let Ok(ias_ptr) =
                    com_query_interface(es.context as *mut c_void, &IID_ITF_INSERT_AT_SELECTION)
                {
                    let ias = ias_ptr as *mut ITfInsertAtSelection;
                    let utf16: Vec<u16> = text.encode_utf16().collect();
                    let mut range: *mut ITfRange = ptr::null_mut();
                    let hr_ins = ((*(*ias).lp_vtbl).insert_text_at_selection)(
                        ias_ptr,
                        ec,
                        0,
                        utf16.as_ptr(),
                        utf16.len() as i32,
                        &mut range,
                    );
                    if hr_ins >= 0 {
                        wrote_ok = true;
                    }
                    if !range.is_null() {
                        com_release(range as *mut c_void);
                    }
                    com_release(ias_ptr);
                }
                if wrote_ok && let Some(ref ack) = es.commit_ack {
                    ack.store(true, Ordering::Release);
                }
            },
            TsfEditAction::CancelComposition => unsafe {
                if !active_comp.is_null() {
                    let comp = active_comp;
                    active_comp = ptr::null_mut();
                    let mut range: *mut ITfRange = ptr::null_mut();
                    if ((*(*comp).lp_vtbl).get_range)(comp as *mut c_void, &mut range) >= 0
                        && !range.is_null()
                    {
                        let mut view: *mut ITfContextView = ptr::null_mut();
                        if ((*(*es.context).lp_vtbl).get_active_view)(
                            es.context as *mut c_void,
                            &mut view,
                        ) >= 0
                            && !view.is_null()
                        {
                            let mut rc = TsfRect::default();
                            let mut clipped: BOOL = 0;
                            if ((*(*view).lp_vtbl).get_text_ext)(
                                view as *mut c_void,
                                ec,
                                range,
                                &mut rc,
                                &mut clipped,
                            ) >= 0
                                && (rc.right > rc.left || rc.bottom > rc.top)
                            {
                                caret_rect = ScreenRect::new(rc.left, rc.top, rc.right, rc.bottom);
                            }
                            com_release(view as *mut c_void);
                        }
                        let mut dummy_rect = caret_rect;
                        let mut dummy_vert = None;
                        set_range_text_and_move_caret(
                            es.context,
                            ec,
                            range,
                            "",
                            TextRange { start: 0, end: 0 },
                            &mut dummy_rect,
                            &mut dummy_vert,
                        );
                        com_release(range as *mut c_void);
                    }
                    let _ = ((*(*comp).lp_vtbl).end_composition)(comp as *mut c_void, ec);
                    com_release(comp as *mut c_void);
                }
            },
            TsfEditAction::UpdateCandidatePopup {
                visible,
                items,
                annotations,
                selected,
                page_start: _,
                page_size,
                is_prediction,
            } => {
                if visible && !items.is_empty() {
                    if !ui_element.is_null() {
                        unsafe { (*ui_element).update(&items, selected, page_size) };
                    }
                    if !ptim_for_ui.is_null()
                        && !ui_element.is_null()
                        && let Ok(uem_ptr) = unsafe {
                            com_query_interface(
                                ptim_for_ui as *mut c_void,
                                &IID_ITF_UI_ELEMENT_MGR,
                            )
                        }
                    {
                        let uem = uem_ptr as *mut ITfUIElementMgr;
                        if ui_element_id == TF_INVALID_UIELEMENTID {
                            let mut show_flag: BOOL = if ui_element_only { 0 } else { 1 };
                            let mut elem_id: DWORD = TF_INVALID_UIELEMENTID;
                            let hr = unsafe {
                                ((*(*uem).lp_vtbl).begin_ui_element)(
                                    uem_ptr,
                                    ui_element as *mut c_void,
                                    &mut show_flag,
                                    &mut elem_id,
                                )
                            };
                            if hr >= 0 {
                                ui_element_id = elem_id;
                                host_allows_ui = show_flag != 0;
                            }
                        } else {
                            unsafe {
                                let _ = ((*(*uem).lp_vtbl).update_ui_element)(uem_ptr, ui_element_id);
                            }
                        }
                        unsafe { com_release(uem_ptr) };
                    }

                    #[cfg(target_os = "windows")]
                    let (work_area, dpi) =
                        crate::win32_theme::win32_dpi::query_work_area_and_dpi_for_rect(
                            caret_rect,
                            ptr::null_mut(),
                        );
                    #[cfg(not(target_os = "windows"))]
                    let (work_area, dpi) = (
                        ScreenRect::new(0, 0, 1920, 1080),
                        crate::win32_theme::BASE_DPI,
                    );
                    let eff_vertical = detected_vertical.unwrap_or(last_vertical);
                    let layout = CandidatePopupLayout::compute_paged(
                        caret_rect,
                        work_area,
                        &items,
                        &annotations,
                        selected,
                        dpi,
                        page_size,
                        is_prediction,
                        eff_vertical,
                    )
                    .map(|l| l.with_active_mode(forced_mode));
                    popup_change = Some(layout);
                } else {
                    if ui_element_id != TF_INVALID_UIELEMENTID
                        && !ptim_for_ui.is_null()
                        && let Ok(uem_ptr) = unsafe {
                            com_query_interface(
                                ptim_for_ui as *mut c_void,
                                &IID_ITF_UI_ELEMENT_MGR,
                            )
                        }
                    {
                        let uem = uem_ptr as *mut ITfUIElementMgr;
                        unsafe {
                            let _ = ((*(*uem).lp_vtbl).end_ui_element)(uem_ptr, ui_element_id);
                            com_release(uem_ptr);
                        }
                        ui_element_id = TF_INVALID_UIELEMENTID;
                    }
                    popup_change = Some(None);
                }
            }
        }
    }

    if !ui_element.is_null() {
        unsafe { com_release(ui_element as *mut c_void) };
    }
    if !ptim_for_ui.is_null() {
        unsafe { com_release(ptim_for_ui as *mut c_void) };
    }

    #[cfg(target_os = "windows")]
    if !es.open_teach_after {
        if ctrl_composing && !ctrl_selecting && forced_mode != ForcedModeBadge::Auto {
            let (work_area, dpi) = crate::win32_theme::win32_dpi::query_work_area_and_dpi_for_rect(
                caret_rect,
                ptr::null_mut(),
            );
            let strip = CandidatePopupLayout::compute_mode_strip_with_dpi(
                caret_rect,
                work_area,
                forced_mode,
                dpi,
            );
            popup_change = Some(Some(strip));
        } else if (!ctrl_composing || (!ctrl_selecting && forced_mode == ForcedModeBadge::Auto))
            && popup_change.is_none()
            && had_last_popup
        {
            popup_change = Some(None);
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (ctrl_composing, ctrl_selecting, forced_mode, had_last_popup);

    let suppress_overlay = ui_element_only || !host_allows_ui;
    let mut still_active = false;
    #[cfg(target_os = "windows")]
    let mut need_bridge_init = false;

    if let Ok(mut guard) = svc.state.lock() {
        guard.last_caret_rect = caret_rect;
        if let Some(vert) = detected_vertical {
            guard.last_vertical = vert;
        }
        guard.ui_element_id = ui_element_id;
        guard.host_allows_ui = host_allows_ui;
        if let Some(ref new_layout) = popup_change {
            guard.last_popup_layout.clone_from(new_layout);
        }
        still_active = !guard.thread_mgr.is_null();
        if still_active && guard.composition.is_null() {
            guard.composition = active_comp;
            active_comp = ptr::null_mut();
        }
        #[cfg(target_os = "windows")]
        if still_active
            && !suppress_overlay
            && guard.ui_bridge.is_none()
            && matches!(popup_change, Some(Some(_)))
        {
            need_bridge_init = true;
        }
    }

    if !active_comp.is_null() {
        unsafe {
            com_release(active_comp as *mut c_void);
        }
    }

    #[cfg(target_os = "windows")]
    if need_bridge_init {
        let new_bridge = create_winui_overlay_bridge(es.tip);
        if let Ok(mut guard) = svc.state.lock()
            && !guard.thread_mgr.is_null()
            && guard.ui_bridge.is_none()
        {
            guard.ui_bridge = Some(new_bridge);
        }
    }

    #[cfg(target_os = "windows")]
    if let Some(change) = popup_change
        && let Ok(guard) = svc.state.lock()
        && let Some(ref bridge) = guard.ui_bridge
    {
        match change {
            Some(lay) if still_active && !suppress_overlay => {
                bridge.show_candidates(caret_rect, &lay);
            }
            _ => {
                bridge.hide_candidates();
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = suppress_overlay;
    #[cfg(target_os = "windows")]
    if es.open_teach_after && still_active {
        unsafe {
            open_winui_teach_popup_now(es.tip);
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (still_active, es.open_teach_after);

    if let Some(ref ack) = es.commit_ack
        && !ack.load(Ordering::Acquire)
    {
        return E_FAIL;
    }

    S_OK
}

#[cfg(target_os = "windows")]
fn create_winui_overlay_bridge(
    outer: *mut HalfcutTipService,
) -> crate::ui_host_client::win32_bridge::WinUiOverlayBridge {
    let hinst = win_reg::resolve_dll_hinstance();
    crate::ui_host_client::win32_bridge::WinUiOverlayBridge::new(
        hinst,
        current_dll_path(),
        on_winui_candidate_popup_action,
        on_winui_teach_popup_event,
        outer as *mut c_void,
    )
}

#[cfg(target_os = "windows")]
unsafe fn on_winui_candidate_popup_action(ctx: *mut c_void, wire_key: halfcut_ipc::WireKey) {
    if ctx.is_null() {
        return;
    }
    let outer = ctx as *mut HalfcutTipService;
    let svc = unsafe { &*outer };

    let (actions, tid, ptim) = match svc.state.lock() {
        Ok(mut g) => {
            if g.pending_teach.is_some() || g.thread_mgr.is_null() {
                return;
            }
            let act = g.controller.on_wire_key(wire_key);
            if act.is_empty() {
                return;
            }
            let tm = g.thread_mgr;
            unsafe {
                com_add_ref(tm as *mut c_void);
            }
            (act, g.tid, tm)
        }
        Err(_) => return,
    };

    let target_pic = unsafe { resolve_top_context_from_thread_mgr(ptim) };
    if !target_pic.is_null() {
        let session = unsafe { HalfcutEditSession::new_boxed(outer, target_pic, actions) };
        let mut hr_session: HRESULT = S_OK;
        unsafe {
            let _ = ((*(*target_pic).lp_vtbl).request_edit_session)(
                target_pic as *mut c_void,
                tid,
                session as *mut c_void,
                TF_ES_ASYNCDONTCARE | TF_ES_READWRITE,
                &mut hr_session,
            );
            com_release(session as *mut c_void);
            com_release(target_pic as *mut c_void);
        }
    }
    unsafe {
        com_release(ptim as *mut c_void);
    }
}

#[cfg(target_os = "windows")]
unsafe fn open_winui_teach_popup_now(outer: *mut HalfcutTipService) {
    if outer.is_null() {
        return;
    }
    let svc = unsafe { &*outer };
    let (snap, caret_raw, prev_popup, host_focus_hwnd, host_fg_hwnd, need_bridge, active) =
        match svc.state.lock() {
            Ok(g) => {
                let Some(ref p) = g.pending_teach else {
                    return;
                };
                (
                    p.snapshot.clone(),
                    g.last_caret_rect,
                    g.last_popup_layout.clone(),
                    p.host_focus_hwnd,
                    p.host_fg_hwnd,
                    g.ui_bridge.is_none(),
                    !g.thread_mgr.is_null(),
                )
            }
            Err(_) => return,
        };
    if !active {
        return;
    }
    if need_bridge {
        let new_bridge = create_winui_overlay_bridge(outer);
        if let Ok(mut g) = svc.state.lock()
            && !g.thread_mgr.is_null()
            && g.ui_bridge.is_none()
        {
            g.ui_bridge = Some(new_bridge);
        }
    }

    let caret = crate::teach_ui::win32_focus::resolve_best_caret_rect(caret_raw, host_focus_hwnd);
    let (work_area, dpi) =
        crate::win32_theme::win32_dpi::query_work_area_and_dpi_for_rect(caret, host_focus_hwnd);
    let layout = TeachPopupLayout::compute_for_session(
        caret,
        prev_popup.as_ref(),
        work_area,
        &snap.raw_keys,
        &snap.initial_surface,
        dpi,
    );

    crate::teach_ui::win32_focus::grant_foreground_activation();

    let payload = crate::ui_host_client::TeachOverlayPayload {
        target_fg_hwnd: host_fg_hwnd as usize as u64,
        target_focus_hwnd: host_focus_hwnd as usize as u64,
        caret,
        cand_anchor: prev_popup.map(|p| (p.x, p.y, p.width, p.height)),
        raw_keys: layout.raw_keys,
        initial_surface: snap.initial_surface,
        context_text: layout.context_text,
    };

    if let Ok(mut g) = svc.state.lock() {
        g.last_popup_layout = None;
        if !g.thread_mgr.is_null()
            && let Some(ref bridge) = g.ui_bridge
        {
            bridge.show_teach(payload);
        }
    }
}

#[cfg(target_os = "windows")]
unsafe fn on_winui_teach_popup_event(ctx: *mut c_void, event: TeachPopupEvent) {
    if ctx.is_null() {
        return;
    }
    let outer = ctx as *mut HalfcutTipService;
    let svc = unsafe { &*outer };

    let (pending_opt, tid, ptim) = match svc.state.lock() {
        Ok(mut g) => {
            g.ctrl_double_tap.reset();
            g.last_popup_layout = None;
            if let Some(ref bridge) = g.ui_bridge {
                bridge.hide_candidates();
            }
            let p = g.pending_teach.take();
            let tm = if !g.thread_mgr.is_null() {
                unsafe {
                    com_add_ref(g.thread_mgr as *mut c_void);
                }
                g.thread_mgr
            } else {
                ptr::null_mut()
            };
            (p, g.tid, tm)
        }
        Err(_) => return,
    };

    let Some(mut pending) = pending_opt else {
        if !ptim.is_null() {
            unsafe {
                com_release(ptim as *mut c_void);
            }
        }
        return;
    };

    match event {
        TeachPopupEvent::Dismiss => {
            if let Ok(mut g) = svc.state.lock() {
                let _ = g.controller.abort_local_only();
            }
        }
        TeachPopupEvent::Cancel => {
            crate::teach_ui::win32_focus::restore_host_window_focus(
                pending.host_focus_hwnd,
                pending.host_fg_hwnd,
            );
            let restore_actions = svc
                .state
                .lock()
                .map(|mut g| {
                    g.controller
                        .cancel_teach_restore(&pending.snapshot.raw_keys)
                })
                .unwrap_or_default();
            if !restore_actions.is_empty() {
                let active_ctx = unsafe { resolve_top_context_from_thread_mgr(ptim) };
                let target_pic = if !active_ctx.is_null() {
                    active_ctx
                } else {
                    pending.host_pic
                };
                if !target_pic.is_null() {
                    let session = unsafe {
                        HalfcutEditSession::new_boxed(outer, target_pic, restore_actions)
                    };
                    let mut hr_session: HRESULT = S_OK;
                    unsafe {
                        let _ = ((*(*target_pic).lp_vtbl).request_edit_session)(
                            target_pic as *mut c_void,
                            tid,
                            session as *mut c_void,
                            TF_ES_ASYNCDONTCARE | TF_ES_READWRITE,
                            &mut hr_session,
                        );
                        com_release(session as *mut c_void);
                    }
                }
                if !active_ctx.is_null() {
                    unsafe {
                        com_release(active_ctx as *mut c_void);
                    }
                }
            }
        }
        TeachPopupEvent::Submit(final_text) => {
            if let Ok(mut g) = svc.state.lock() {
                let _ = g
                    .controller
                    .complete_teach_submit(&pending.snapshot.raw_keys, &final_text);
            }
            crate::teach_ui::win32_focus::restore_host_window_focus(
                pending.host_focus_hwnd,
                pending.host_fg_hwnd,
            );

            let active_ctx = unsafe { resolve_top_context_from_thread_mgr(ptim) };
            let target_pic = if !active_ctx.is_null() {
                active_ctx
            } else {
                std::mem::replace(&mut pending.host_pic, ptr::null_mut())
            };

            let mut committed_via_tsf = false;
            if !target_pic.is_null() {
                const TF_S_ASYNC: HRESULT = 0x0004_0300;
                let commit_actions = vec![
                    TsfEditAction::StartComposition,
                    TsfEditAction::EndCompositionCommit {
                        text: final_text.clone(),
                    },
                ];
                let ack = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let sync_session = unsafe {
                    HalfcutEditSession::new_boxed_with_commit_ack(
                        outer,
                        target_pic,
                        commit_actions.clone(),
                        std::sync::Arc::clone(&ack),
                    )
                };
                let mut hr_session: HRESULT = S_OK;
                let hr_sync = unsafe {
                    ((*(*target_pic).lp_vtbl).request_edit_session)(
                        target_pic as *mut c_void,
                        tid,
                        sync_session as *mut c_void,
                        TF_ES_SYNC | TF_ES_READWRITE,
                        &mut hr_session,
                    )
                };
                unsafe {
                    com_release(sync_session as *mut c_void);
                }

                if hr_sync >= 0 && hr_session >= 0 && ack.load(Ordering::Acquire) {
                    committed_via_tsf = true;
                } else if !ack.load(Ordering::Acquire) {
                    let async_session = unsafe {
                        HalfcutEditSession::new_boxed_with_commit_ack(
                            outer,
                            target_pic,
                            commit_actions,
                            std::sync::Arc::clone(&ack),
                        )
                    };
                    let mut hr_async_sess: HRESULT = S_OK;
                    let hr_async = unsafe {
                        ((*(*target_pic).lp_vtbl).request_edit_session)(
                            target_pic as *mut c_void,
                            tid,
                            async_session as *mut c_void,
                            TF_ES_ASYNCDONTCARE | TF_ES_READWRITE,
                            &mut hr_async_sess,
                        )
                    };
                    unsafe {
                        com_release(async_session as *mut c_void);
                    }
                    if hr_async == TF_S_ASYNC
                        || (hr_async >= 0 && hr_async_sess >= 0 && ack.load(Ordering::Acquire))
                    {
                        committed_via_tsf = true;
                    }
                }
            }

            if !active_ctx.is_null() {
                unsafe {
                    com_release(active_ctx as *mut c_void);
                }
            } else if !target_pic.is_null() {
                unsafe {
                    com_release(target_pic as *mut c_void);
                }
            }

            if !committed_via_tsf {
                crate::teach_ui::win32_focus::send_unicode_text_via_sendinput(&final_text);
            }
        }
    }

    if !ptim.is_null() {
        unsafe {
            com_release(ptim as *mut c_void);
        }
    }
}

// ============================================================================
// IClassFactory & DLL Entrypoints
// ============================================================================

static CLASS_FACTORY_VTBL: IClassFactoryVtbl = IClassFactoryVtbl {
    base: IUnknownVtbl {
        query_interface: cf_query_interface,
        add_ref: cf_add_ref,
        release: cf_release,
    },
    create_instance: cf_create_instance,
    lock_server: cf_lock_server,
};

#[repr(C)]
pub struct ClassFactory {
    lp_vtbl: *const IClassFactoryVtbl,
    ref_count: AtomicU32,
}

impl ClassFactory {
    pub fn new_boxed() -> *mut Self {
        DLL_REF_COUNT.fetch_add(1, Ordering::Relaxed);
        Box::into_raw(Box::new(Self {
            lp_vtbl: &CLASS_FACTORY_VTBL,
            ref_count: AtomicU32::new(1),
        }))
    }
}

unsafe extern "system" fn cf_query_interface(
    this: *mut c_void,
    riid: *const Guid,
    ppv_object: *mut *mut c_void,
) -> HRESULT {
    if ppv_object.is_null() {
        return E_POINTER;
    }
    unsafe {
        *ppv_object = ptr::null_mut();
    }
    if this.is_null() || riid.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { *riid };
    if iid == IID_IUNKNOWN || iid == IID_ICLASS_FACTORY {
        unsafe {
            *ppv_object = this;
            cf_add_ref(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn cf_add_ref(this: *mut c_void) -> ULONG {
    let cf = unsafe { &*(this as *const ClassFactory) };
    cf.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn cf_release(this: *mut c_void) -> ULONG {
    let cf = unsafe { &*(this as *const ClassFactory) };
    let prev = cf.ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        unsafe {
            drop(Box::from_raw(this as *mut ClassFactory));
        }
        DLL_REF_COUNT.fetch_sub(1, Ordering::Release);
    }
    prev.saturating_sub(1)
}

unsafe extern "system" fn cf_create_instance(
    _this: *mut c_void,
    p_unk_outer: *mut c_void,
    riid: *const Guid,
    ppv_object: *mut *mut c_void,
) -> HRESULT {
    if ppv_object.is_null() {
        return E_POINTER;
    }
    unsafe {
        *ppv_object = ptr::null_mut();
    }
    if !p_unk_outer.is_null() {
        return CLASS_E_NOAGGREGATION;
    }
    if riid.is_null() {
        return E_POINTER;
    }
    let tip = HalfcutTipService::new_boxed_default();
    let hr = unsafe { HalfcutTipService::qi_outer(tip, riid, ppv_object) };
    unsafe {
        HalfcutTipService::release_outer(tip);
    }
    hr
}

unsafe extern "system" fn cf_lock_server(_this: *mut c_void, f_lock: BOOL) -> HRESULT {
    if f_lock != 0 {
        DLL_REF_COUNT.fetch_add(1, Ordering::Relaxed);
    } else {
        DLL_REF_COUNT.fetch_sub(1, Ordering::Release);
    }
    S_OK
}

/// Cross-platform entry helper implementing `DllGetClassObject` semantics.
///
/// # Safety
/// If non-null, `rclsid`, `riid`, and `ppv` must point to valid readable/writable COM memory for the duration of the call.
pub unsafe fn dll_get_class_object_impl(
    rclsid: *const Guid,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe {
        *ppv = ptr::null_mut();
    }
    if rclsid.is_null() || riid.is_null() {
        return E_POINTER;
    }
    let clsid = unsafe { *rclsid };
    if clsid != CLSID_HALFCUT_TIP {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory = ClassFactory::new_boxed() as *mut c_void;
    let hr = unsafe { cf_query_interface(factory, riid, ppv) };
    unsafe {
        cf_release(factory);
    }
    hr
}

pub fn dll_can_unload_now_impl() -> HRESULT {
    if active_dll_ref_count() == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

#[cfg(target_os = "windows")]
mod win_reg {
    use super::*;
    use crate::registry::{
        ALL_HALFCUT_TIP_CATEGORIES, GUID_HALFCUT_PROFILE, HALFCUT_DLL_NAME, HALFCUT_LANGID_JA_JP,
        HALFCUT_TIP_NAME,
    };

    type HKEY = *mut c_void;

    const HKEY_CURRENT_USER: HKEY = 0x8000_0001_usize as HKEY;
    const HKEY_LOCAL_MACHINE: HKEY = 0x8000_0002_usize as HKEY;
    const KEY_READ: DWORD = 0x0002_0019;
    const KEY_WRITE: DWORD = 0x0002_0006;
    const REG_OPTION_NON_VOLATILE: DWORD = 0;
    const REG_SZ: DWORD = 1;
    const REG_DWORD: DWORD = 4;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ILOT_UNINSTALL: DWORD = 0x0000_0001;

    const DLL_PROCESS_ATTACH: DWORD = 1;
    const COINIT_APARTMENTTHREADED: DWORD = 0x2;
    const CLSCTX_INPROC_SERVER: DWORD = 0x1;
    const GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT: DWORD = 0x2;
    const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: DWORD = 0x4;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleFileNameW(h_module: *mut c_void, lp_filename: *mut u16, n_size: DWORD)
        -> DWORD;
        fn GetModuleHandleExW(
            dw_flags: DWORD,
            lp_module_name: *const u16,
            ph_module: *mut *mut c_void,
        ) -> BOOL;
        fn DisableThreadLibraryCalls(h_lib_module: *mut c_void) -> BOOL;
        fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *const c_void;
        fn FreeLibrary(h_lib_module: *mut c_void) -> BOOL;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOpenKeyExW(
            h_key: HKEY,
            lp_sub_key: *const u16,
            ul_options: DWORD,
            sam_desired: DWORD,
            phk_result: *mut HKEY,
        ) -> i32;
        fn RegCreateKeyExW(
            h_key: HKEY,
            lp_sub_key: *const u16,
            reserved: DWORD,
            lp_class: *const u16,
            dw_options: DWORD,
            sam_desired: DWORD,
            lp_security_attributes: *const c_void,
            phk_result: *mut HKEY,
            lpdw_disposition: *mut DWORD,
        ) -> i32;
        fn RegSetValueExW(
            h_key: HKEY,
            lp_value_name: *const u16,
            reserved: DWORD,
            dw_type: DWORD,
            lp_data: *const u8,
            cb_data: DWORD,
        ) -> i32;
        fn RegCloseKey(h_key: HKEY) -> i32;
        fn RegDeleteTreeW(h_key: HKEY, lp_sub_key: *const u16) -> i32;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: DWORD) -> HRESULT;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: DWORD,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> HRESULT;
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn resolve_dll_hinstance() -> *mut c_void {
        let cached = DLL_HINSTANCE.load(Ordering::Acquire);
        if !cached.is_null() {
            return cached;
        }
        let mut hmod: *mut c_void = ptr::null_mut();
        let ok = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                    | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                resolve_dll_hinstance as *const () as *const u16,
                &mut hmod,
            )
        };
        if ok != 0 && !hmod.is_null() {
            DLL_HINSTANCE.store(hmod, Ordering::Release);
            hmod
        } else {
            ptr::null_mut()
        }
    }

    pub fn get_this_dll_path() -> Result<String, HRESULT> {
        let hinst = resolve_dll_hinstance();
        let mut buf = vec![0u16; 1024];
        let len = unsafe { GetModuleFileNameW(hinst, buf.as_mut_ptr(), buf.len() as DWORD) };
        if len == 0 || (len as usize) >= buf.len() {
            return Ok(HALFCUT_DLL_NAME.to_string());
        }
        Ok(String::from_utf16_lossy(&buf[..len as usize]))
    }

    fn reg_set_sz_hive(
        hive: HKEY,
        subkey: &str,
        name: Option<&str>,
        value: &str,
    ) -> Result<(), i32> {
        let subkey_w = to_wide_null(subkey);
        let value_w = to_wide_null(value);
        let name_w = name.map(to_wide_null);
        let name_ptr = name_w.as_ref().map_or(ptr::null(), |v| v.as_ptr());

        let mut hkey: HKEY = ptr::null_mut();
        let status = unsafe {
            RegCreateKeyExW(
                hive,
                subkey_w.as_ptr(),
                0,
                ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                ptr::null(),
                &mut hkey,
                ptr::null_mut(),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(status);
        }

        let byte_len = (value_w.len() * std::mem::size_of::<u16>()) as DWORD;
        let set_status = unsafe {
            RegSetValueExW(
                hkey,
                name_ptr,
                0,
                REG_SZ,
                value_w.as_ptr() as *const u8,
                byte_len,
            )
        };
        unsafe {
            RegCloseKey(hkey);
        }
        if set_status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(set_status)
        }
    }

    fn reg_set_dword_hive(hive: HKEY, subkey: &str, name: &str, value: u32) -> Result<(), i32> {
        let subkey_w = to_wide_null(subkey);
        let name_w = to_wide_null(name);
        let mut hkey: HKEY = ptr::null_mut();
        let status = unsafe {
            RegCreateKeyExW(
                hive,
                subkey_w.as_ptr(),
                0,
                ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                ptr::null(),
                &mut hkey,
                ptr::null_mut(),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(status);
        }

        let bytes = value.to_le_bytes();
        let set_status = unsafe {
            RegSetValueExW(
                hkey,
                name_w.as_ptr(),
                0,
                REG_DWORD,
                bytes.as_ptr(),
                bytes.len() as DWORD,
            )
        };
        unsafe {
            RegCloseKey(hkey);
        }
        if set_status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(set_status)
        }
    }

    fn write_registry_tree(hive: HKEY, dll_path: &str) -> Result<(), i32> {
        let clsid = CLSID_HALFCUT_TIP.to_windows_guid_string();
        let profile = GUID_HALFCUT_PROFILE.to_windows_guid_string();
        let langid = format!("0x{HALFCUT_LANGID_JA_JP:08X}");

        let clsid_key = format!("Software\\Classes\\CLSID\\{clsid}");
        let inproc_key = format!("{clsid_key}\\InprocServer32");
        let tip_key =
            format!("Software\\Microsoft\\CTF\\TIP\\{clsid}\\LanguageProfile\\{langid}\\{profile}");

        reg_set_sz_hive(hive, &clsid_key, None, HALFCUT_TIP_NAME)?;
        reg_set_sz_hive(hive, &inproc_key, None, dll_path)?;
        reg_set_sz_hive(hive, &inproc_key, Some("ThreadingModel"), "Apartment")?;
        reg_set_sz_hive(hive, &tip_key, Some("Description"), HALFCUT_TIP_NAME)?;
        reg_set_sz_hive(hive, &tip_key, Some("IconFile"), dll_path)?;
        reg_set_dword_hive(hive, &tip_key, "IconIndex", 0)?;
        reg_set_dword_hive(hive, &tip_key, "Enable", 1)?;

        for cat_guid in ALL_HALFCUT_TIP_CATEGORIES {
            let cat = cat_guid.to_windows_guid_string();
            let cat_item_key =
                format!("Software\\Microsoft\\CTF\\TIP\\{clsid}\\Category\\Item\\{clsid}\\{cat}");
            let cat_rev_key = format!(
                "Software\\Microsoft\\CTF\\TIP\\{clsid}\\Category\\Category\\{cat}\\{clsid}"
            );
            reg_set_sz_hive(hive, &cat_item_key, None, "")?;
            reg_set_sz_hive(hive, &cat_rev_key, None, "")?;
        }
        Ok(())
    }

    fn tip_layout_id_for(clsid: &Guid) -> String {
        format!(
            "{HALFCUT_LANGID_JA_JP:04X}:{}{}",
            clsid.to_windows_guid_string(),
            GUID_HALFCUT_PROFILE.to_windows_guid_string()
        )
    }

    fn invoke_input_dll_fn(proc_name: &std::ffi::CStr, clsid: &Guid, flags: DWORD) {
        type LayoutOrTipFn = unsafe extern "system" fn(*const u16, DWORD) -> BOOL;
        let input_dll_w = to_wide_null("input.dll");
        let h_input = unsafe { LoadLibraryW(input_dll_w.as_ptr()) };
        if h_input.is_null() {
            return;
        }
        let proc_ptr = unsafe { GetProcAddress(h_input, proc_name.as_ptr().cast()) };
        if !proc_ptr.is_null() {
            let pfn: LayoutOrTipFn = unsafe { std::mem::transmute(proc_ptr) };
            let tip_w = to_wide_null(&tip_layout_id_for(clsid));
            unsafe {
                let _ = pfn(tip_w.as_ptr(), flags);
            }
        }
        unsafe {
            let _ = FreeLibrary(h_input);
        }
    }

    fn invoke_install_layout_or_tip(clsid: &Guid, flags: DWORD) {
        invoke_input_dll_fn(c"InstallLayoutOrTip", clsid, flags);
    }

    fn invoke_set_default_layout_or_tip(clsid: &Guid, flags: DWORD) {
        invoke_input_dll_fn(c"SetDefaultLayoutOrTip", clsid, flags);
    }

    fn reg_subkey_exists(hive: HKEY, subkey: &str) -> bool {
        let subkey_w = to_wide_null(subkey);
        let mut hkey: HKEY = ptr::null_mut();
        let status = unsafe { RegOpenKeyExW(hive, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey) };
        if status == ERROR_SUCCESS {
            if !hkey.is_null() {
                unsafe {
                    RegCloseKey(hkey);
                }
            }
            true
        } else {
            false
        }
    }

    fn clsid_present_in_registry(clsid: &Guid) -> bool {
        let clsid_str = clsid.to_windows_guid_string();
        let tip_subkey = format!("Software\\Microsoft\\CTF\\TIP\\{clsid_str}");
        let cls_subkey = format!("Software\\Classes\\CLSID\\{clsid_str}");
        for hive in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            if reg_subkey_exists(hive, &tip_subkey) || reg_subkey_exists(hive, &cls_subkey) {
                return true;
            }
        }
        false
    }

    fn purge_clsid_in_current_context(
        cat_ptr: *mut c_void,
        prof_ptr: *mut c_void,
        mgr_ptr: *mut c_void,
        target_clsid: &Guid,
        uninstall_user_tip: bool,
    ) {
        if uninstall_user_tip {
            invoke_install_layout_or_tip(target_clsid, ILOT_UNINSTALL);
        }
        if !cat_ptr.is_null() {
            let cat_mgr = cat_ptr as *mut ITfCategoryMgr;
            for cat_guid in ALL_HALFCUT_TIP_CATEGORIES {
                unsafe {
                    let _ = ((*(*cat_mgr).lp_vtbl).unregister_category)(
                        cat_ptr,
                        target_clsid,
                        cat_guid,
                        target_clsid,
                    );
                }
            }
        }
        if !mgr_ptr.is_null() {
            let mgr = mgr_ptr as *mut ITfInputProcessorProfileMgr;
            unsafe {
                let _ = ((*(*mgr).lp_vtbl).deactivate_profile)(
                    mgr_ptr,
                    TF_PROFILETYPE_INPUTPROCESSOR,
                    HALFCUT_LANGID_JA_JP,
                    target_clsid,
                    &GUID_HALFCUT_PROFILE,
                    ptr::null_mut(),
                    TF_IPPMF_FORSESSION | TF_IPPMF_DISABLEPROFILE,
                );
                let _ = ((*(*mgr).lp_vtbl).release_input_processor)(
                    mgr_ptr,
                    target_clsid,
                    TF_RIP_FLAG_FREEUNUSEDLIBRARIES,
                );
            }
        }
        if !prof_ptr.is_null() {
            let prof = prof_ptr as *mut ITfInputProcessorProfiles;
            unsafe {
                let _ = ((*(*prof).lp_vtbl).enable_language_profile)(
                    prof_ptr,
                    target_clsid,
                    HALFCUT_LANGID_JA_JP,
                    &GUID_HALFCUT_PROFILE,
                    0,
                );
                let _ = ((*(*prof).lp_vtbl).remove_language_profile)(
                    prof_ptr,
                    target_clsid,
                    HALFCUT_LANGID_JA_JP,
                    &GUID_HALFCUT_PROFILE,
                );
                let _ = ((*(*prof).lp_vtbl).unregister)(prof_ptr, target_clsid);
            }
        }

        let clsid_str = target_clsid.to_windows_guid_string();
        let tip_key = to_wide_null(&format!("Software\\Microsoft\\CTF\\TIP\\{clsid_str}"));
        let clsid_key = to_wide_null(&format!("Software\\Classes\\CLSID\\{clsid_str}"));
        for hive in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            unsafe {
                RegDeleteTreeW(hive, tip_key.as_ptr());
                RegDeleteTreeW(hive, clsid_key.as_ptr());
            }
        }
    }

    fn activate_current_profile_session_wide(prof_ptr: *mut c_void) {
        if prof_ptr.is_null() {
            return;
        }
        invoke_set_default_layout_or_tip(&CLSID_HALFCUT_TIP, 0);
        let prof = prof_ptr as *mut ITfInputProcessorProfiles;
        unsafe {
            let _ = ((*(*prof).lp_vtbl).enable_language_profile)(
                prof_ptr,
                &CLSID_HALFCUT_TIP,
                HALFCUT_LANGID_JA_JP,
                &GUID_HALFCUT_PROFILE,
                1,
            );
            let _ = ((*(*prof).lp_vtbl).enable_language_profile_by_default)(
                prof_ptr,
                &CLSID_HALFCUT_TIP,
                HALFCUT_LANGID_JA_JP,
                &GUID_HALFCUT_PROFILE,
                1,
            );
            let _ = ((*(*prof).lp_vtbl).set_default_language_profile)(
                prof_ptr,
                HALFCUT_LANGID_JA_JP,
                &CLSID_HALFCUT_TIP,
                &GUID_HALFCUT_PROFILE,
            );
            let _ = ((*(*prof).lp_vtbl).activate_language_profile)(
                prof_ptr,
                &CLSID_HALFCUT_TIP,
                HALFCUT_LANGID_JA_JP,
                &GUID_HALFCUT_PROFILE,
            );
        }
        if let Ok(mgr_ptr) =
            unsafe { com_query_interface(prof_ptr, &IID_ITF_INPUT_PROCESSOR_PROFILE_MGR) }
        {
            let mgr = mgr_ptr as *mut ITfInputProcessorProfileMgr;
            unsafe {
                let _ = ((*(*mgr).lp_vtbl).activate_profile)(
                    mgr_ptr,
                    TF_PROFILETYPE_INPUTPROCESSOR,
                    HALFCUT_LANGID_JA_JP,
                    &CLSID_HALFCUT_TIP,
                    &GUID_HALFCUT_PROFILE,
                    ptr::null_mut(),
                    TF_IPPMF_FORSESSION | TF_IPPMF_ENABLEPROFILE,
                );
                com_release(mgr_ptr);
            }
        }
    }

    fn register_with_msctf(dll_path: &str) {
        let hr_init = unsafe { CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED) };
        let should_uninit = hr_init == S_OK || hr_init == S_FALSE;

        let mut cat_ptr: *mut c_void = ptr::null_mut();
        let _ = unsafe {
            CoCreateInstance(
                &CLSID_TF_CATEGORY_MGR,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_ITF_CATEGORY_MGR,
                &mut cat_ptr,
            )
        };
        let mut prof_ptr: *mut c_void = ptr::null_mut();
        let _ = unsafe {
            CoCreateInstance(
                &CLSID_TF_INPUT_PROCESSOR_PROFILES,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_ITF_INPUT_PROCESSOR_PROFILES,
                &mut prof_ptr,
            )
        };
        let mgr_ptr = if !prof_ptr.is_null() {
            unsafe { com_query_interface(prof_ptr, &IID_ITF_INPUT_PROCESSOR_PROFILE_MGR) }
                .unwrap_or(ptr::null_mut())
        } else {
            ptr::null_mut()
        };

        if !prof_ptr.is_null() {
            let prof = prof_ptr as *mut ITfInputProcessorProfiles;
            let desc_w: Vec<u16> = HALFCUT_TIP_NAME.encode_utf16().collect();
            let dll_w: Vec<u16> = dll_path.encode_utf16().collect();
            unsafe {
                let _ = ((*(*prof).lp_vtbl).register)(prof_ptr, &CLSID_HALFCUT_TIP);
                let _ = ((*(*prof).lp_vtbl).add_language_profile)(
                    prof_ptr,
                    &CLSID_HALFCUT_TIP,
                    HALFCUT_LANGID_JA_JP,
                    &GUID_HALFCUT_PROFILE,
                    desc_w.as_ptr(),
                    desc_w.len() as ULONG,
                    dll_w.as_ptr(),
                    dll_w.len() as ULONG,
                    0,
                );
            }
        }

        if !cat_ptr.is_null() {
            let cat_mgr = cat_ptr as *mut ITfCategoryMgr;
            for cat_guid in ALL_HALFCUT_TIP_CATEGORIES {
                unsafe {
                    let _ = ((*(*cat_mgr).lp_vtbl).register_category)(
                        cat_ptr,
                        &CLSID_HALFCUT_TIP,
                        cat_guid,
                        &CLSID_HALFCUT_TIP,
                    );
                }
            }
        }

        for old_clsid in crate::registry::previous_halfcut_tip_clsids() {
            if clsid_present_in_registry(&old_clsid) {
                purge_clsid_in_current_context(cat_ptr, prof_ptr, mgr_ptr, &old_clsid, false);
            }
        }

        activate_current_profile_session_wide(prof_ptr);

        unsafe {
            if !mgr_ptr.is_null() {
                com_release(mgr_ptr);
            }
            if !prof_ptr.is_null() {
                com_release(prof_ptr);
            }
            if !cat_ptr.is_null() {
                com_release(cat_ptr);
            }
            if should_uninit {
                CoUninitialize();
            }
        }
    }

    fn unregister_all_halfcut_clsids() {
        let hr_init = unsafe { CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED) };
        let should_uninit = hr_init == S_OK || hr_init == S_FALSE;

        let mut cat_ptr: *mut c_void = ptr::null_mut();
        let _ = unsafe {
            CoCreateInstance(
                &CLSID_TF_CATEGORY_MGR,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_ITF_CATEGORY_MGR,
                &mut cat_ptr,
            )
        };
        let mut prof_ptr: *mut c_void = ptr::null_mut();
        let _ = unsafe {
            CoCreateInstance(
                &CLSID_TF_INPUT_PROCESSOR_PROFILES,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_ITF_INPUT_PROCESSOR_PROFILES,
                &mut prof_ptr,
            )
        };
        let mgr_ptr = if !prof_ptr.is_null() {
            unsafe { com_query_interface(prof_ptr, &IID_ITF_INPUT_PROCESSOR_PROFILE_MGR) }
                .unwrap_or(ptr::null_mut())
        } else {
            ptr::null_mut()
        };

        purge_clsid_in_current_context(cat_ptr, prof_ptr, mgr_ptr, &CLSID_HALFCUT_TIP, true);
        for old_clsid in crate::registry::previous_halfcut_tip_clsids() {
            if clsid_present_in_registry(&old_clsid) {
                purge_clsid_in_current_context(cat_ptr, prof_ptr, mgr_ptr, &old_clsid, true);
            }
        }

        unsafe {
            if !mgr_ptr.is_null() {
                com_release(mgr_ptr);
            }
            if !prof_ptr.is_null() {
                com_release(prof_ptr);
            }
            if !cat_ptr.is_null() {
                com_release(cat_ptr);
            }
            if should_uninit {
                CoUninitialize();
            }
        }
    }

    /// Records the loaded DLL module handle during `DLL_PROCESS_ATTACH`.
    ///
    /// # Safety
    /// When `fdw_reason == DLL_PROCESS_ATTACH`, `hinst_dll` must be a valid Win32 module `HINSTANCE`.
    pub unsafe fn record_dll_hinstance_on_attach(hinst_dll: *mut c_void, fdw_reason: DWORD) {
        if fdw_reason == DLL_PROCESS_ATTACH {
            DLL_HINSTANCE.store(hinst_dll, Ordering::Release);
            unsafe {
                let _ = DisableThreadLibraryCalls(hinst_dll);
            }
        }
    }

    pub fn register_server_for_dll_path(dll_path: &str) -> HRESULT {
        let reg_res = match write_registry_tree(HKEY_LOCAL_MACHINE, dll_path) {
            Ok(()) => Ok(()),
            Err(ERROR_ACCESS_DENIED) => write_registry_tree(HKEY_CURRENT_USER, dll_path),
            Err(e) => Err(e),
        };
        if reg_res.is_err() {
            return SELFREG_E_CLASS;
        }
        register_with_msctf(dll_path);
        S_OK
    }

    pub fn register_current_dll_server() -> HRESULT {
        let Ok(dll_path) = get_this_dll_path() else {
            return SELFREG_E_CLASS;
        };
        register_server_for_dll_path(&dll_path)
    }

    pub fn unregister_all_halfcut_servers() -> HRESULT {
        unregister_all_halfcut_clsids();
        S_OK
    }

    fn refresh_user_tsf_profile() {
        let hr_init = unsafe { CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED) };
        let should_uninit = hr_init == S_OK || hr_init == S_FALSE;

        let mut cat_ptr: *mut c_void = ptr::null_mut();
        let _ = unsafe {
            CoCreateInstance(
                &CLSID_TF_CATEGORY_MGR,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_ITF_CATEGORY_MGR,
                &mut cat_ptr,
            )
        };
        let mut prof_ptr: *mut c_void = ptr::null_mut();
        let _ = unsafe {
            CoCreateInstance(
                &CLSID_TF_INPUT_PROCESSOR_PROFILES,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_ITF_INPUT_PROCESSOR_PROFILES,
                &mut prof_ptr,
            )
        };
        let mgr_ptr = if !prof_ptr.is_null() {
            unsafe { com_query_interface(prof_ptr, &IID_ITF_INPUT_PROCESSOR_PROFILE_MGR) }
                .unwrap_or(ptr::null_mut())
        } else {
            ptr::null_mut()
        };

        // Install the permanent Halfcut TIP into the interactive user's Windows 10/11 keyboard list
        // FIRST, sweep any transient 0.1.7..0.1.9 CLSIDs, and then re-assert Halfcut as the default
        // and active session profile.
        invoke_install_layout_or_tip(&CLSID_HALFCUT_TIP, 0);
        for old_clsid in crate::registry::previous_halfcut_tip_clsids() {
            if clsid_present_in_registry(&old_clsid) {
                purge_clsid_in_current_context(cat_ptr, prof_ptr, mgr_ptr, &old_clsid, true);
            }
        }
        activate_current_profile_session_wide(prof_ptr);

        unsafe {
            if !mgr_ptr.is_null() {
                com_release(mgr_ptr);
            }
            if !prof_ptr.is_null() {
                com_release(prof_ptr);
            }
            if !cat_ptr.is_null() {
                com_release(cat_ptr);
            }
            if should_uninit {
                CoUninitialize();
            }
        }
    }

    /// Shared `DllInstall` implementation supporting `/i:refresh` in the non-elevated user desktop session.
    ///
    /// # Safety
    /// If non-null, `psz_cmd_line` must point to a NUL-terminated UTF-16 command string.
    pub unsafe fn dll_install_for_dll_path(
        dll_path: &str,
        b_install: BOOL,
        psz_cmd_line: *const u16,
    ) -> HRESULT {
        let mut cmd = String::new();
        if !psz_cmd_line.is_null() {
            let mut len = 0usize;
            while len < 256 && unsafe { *psz_cmd_line.add(len) } != 0 {
                len += 1;
            }
            cmd =
                String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(psz_cmd_line, len) });
        }
        if b_install != 0 && cmd.trim().eq_ignore_ascii_case("refresh") {
            refresh_user_tsf_profile();
            return S_OK;
        }
        if b_install != 0 {
            register_server_for_dll_path(dll_path)
        } else {
            unregister_all_halfcut_servers()
        }
    }

    /// Windows DLL load entry point recording the module handle for `GetModuleFileNameW`.
    ///
    /// # Safety
    /// Invoked by the Windows loader with a valid `HINSTANCE` when `fdw_reason == DLL_PROCESS_ATTACH`.
    #[cfg(feature = "cdylib-exports")]
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn DllMain(
        hinst_dll: *mut c_void,
        fdw_reason: DWORD,
        _lpv_reserved: *mut c_void,
    ) -> BOOL {
        unsafe {
            record_dll_hinstance_on_attach(hinst_dll, fdw_reason);
        }
        1
    }

    /// Windows COM class factory entry point exported by `halfcut_win_tsf.dll`.
    ///
    /// # Safety
    /// If non-null, `rclsid`, `riid`, and `ppv` must point to valid readable/writable COM memory.
    #[cfg(feature = "cdylib-exports")]
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn DllGetClassObject(
        rclsid: *const Guid,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        unsafe { dll_get_class_object_impl(rclsid, riid, ppv) }
    }

    #[cfg(feature = "cdylib-exports")]
    #[unsafe(no_mangle)]
    pub extern "system" fn DllCanUnloadNow() -> HRESULT {
        dll_can_unload_now_impl()
    }

    #[cfg(feature = "cdylib-exports")]
    #[unsafe(no_mangle)]
    pub extern "system" fn DllRegisterServer() -> HRESULT {
        register_current_dll_server()
    }

    /// Invoked via `regsvr32.exe /s /n /i:refresh halfcut_win_tsf.dll` in the non-elevated
    /// interactive user desktop session after an update so MSCTF cycles the active language profile.
    ///
    /// # Safety
    /// If non-null, `psz_cmd_line` must point to a NUL-terminated UTF-16 command string.
    #[cfg(feature = "cdylib-exports")]
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn DllInstall(b_install: BOOL, psz_cmd_line: *const u16) -> HRESULT {
        let Ok(dll_path) = get_this_dll_path() else {
            return SELFREG_E_CLASS;
        };
        unsafe { dll_install_for_dll_path(&dll_path, b_install, psz_cmd_line) }
    }

    #[cfg(feature = "cdylib-exports")]
    #[unsafe(no_mangle)]
    pub extern "system" fn DllUnregisterServer() -> HRESULT {
        unregister_all_halfcut_servers()
    }
}

#[cfg(all(target_os = "windows", feature = "cdylib-exports"))]
pub use win_reg::{
    DllCanUnloadNow, DllGetClassObject, DllInstall, DllMain, DllRegisterServer, DllUnregisterServer,
};
#[cfg(target_os = "windows")]
pub use win_reg::{
    dll_install_for_dll_path, get_this_dll_path, record_dll_hinstance_on_attach,
    register_current_dll_server, register_server_for_dll_path, unregister_all_halfcut_servers,
};
