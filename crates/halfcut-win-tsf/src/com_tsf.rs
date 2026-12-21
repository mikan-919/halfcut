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
use std::sync::atomic::{AtomicU32, Ordering};

use crate::candidate_ui::{CandidatePopupLayout, ScreenRect};
use crate::composition::{
    IpcTransport, TeachSessionSnapshot, TransportBackend, TsfEditAction, TsfTipController,
};
use crate::daemon_launcher::ensure_daemon_running_async;
use crate::key_mapper::KeyModifiers;
use crate::registry::{
    CLSID_HALFCUT_TIP, GUID_PRESERVED_KEY_ALT_TILDE, GUID_PRESERVED_KEY_F6, GUID_PRESERVED_KEY_F7,
    GUID_PRESERVED_KEY_F8, GUID_PRESERVED_KEY_F9, GUID_PRESERVED_KEY_F10, GUID_PRESERVED_KEY_F11,
    GUID_PRESERVED_KEY_KANJI, GUID_PRESERVED_KEY_SHIFT_F6, GUID_PRESERVED_KEY_SHIFT_F7,
    GUID_PRESERVED_KEY_SHIFT_F8, GUID_PRESERVED_KEY_SHIFT_F9, GUID_PRESERVED_KEY_SHIFT_F10, Guid,
};
use crate::teach_ui::CtrlDoubleTapDetector;
#[cfg(target_os = "windows")]
use crate::teach_ui::{TeachPopupEvent, TeachPopupLayout};
#[cfg(target_os = "windows")]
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

fn query_keyboard_modifiers() -> KeyModifiers {
    #[cfg(target_os = "windows")]
    {
        use crate::key_mapper::{VK_CAPITAL, VK_CONTROL, VK_MENU, VK_SHIFT};
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetKeyState(n_virt_key: i32) -> i16;
        }
        KeyModifiers {
            shift: unsafe { GetKeyState(VK_SHIFT as i32) } < 0,
            ctrl: unsafe { GetKeyState(VK_CONTROL as i32) } < 0,
            alt: unsafe { GetKeyState(VK_MENU as i32) } < 0,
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

struct TipRuntimeState {
    controller: TsfTipController<Box<dyn TransportBackend + Send>>,
    ctrl_double_tap: CtrlDoubleTapDetector,
    thread_mgr: *mut ITfThreadMgr,
    tid: TfClientId,
    focus_sink_cookie: DWORD,
    key_sink_advised: bool,
    composition: *mut ITfComposition,
    last_caret_rect: ScreenRect,
    last_popup_layout: Option<CandidatePopupLayout>,
    pending_teach: Option<PendingTeachContext>,
    #[cfg(target_os = "windows")]
    popup_window: Option<crate::candidate_ui::win32_popup::Win32CandidateWindow>,
    #[cfg(target_os = "windows")]
    teach_window: Option<crate::teach_ui::win32_teach::Win32TeachWindow>,
}

// Raw COM pointers inside `TipRuntimeState` are accessed only on the apartment-threaded TSF STA
// under `Mutex<TipRuntimeState>`.
unsafe impl Send for TipRuntimeState {}

/// Multi-vtable `#[repr(C)]` COM Text Input Processor object implementing:
/// - `IUnknown` / `ITfTextInputProcessor` / `ITfTextInputProcessorEx` (offset 0)
/// - `ITfKeyEventSink` (`key_sink_vtbl`)
/// - `ITfThreadFocusSink` (`focus_sink_vtbl`)
/// - `ITfCompositionSink` (`comp_sink_vtbl`)
#[repr(C)]
pub struct HalfcutTipService {
    tip_ex_vtbl: *const ITfTextInputProcessorExVtbl,
    key_sink_vtbl: *const ITfKeyEventSinkVtbl,
    focus_sink_vtbl: *const ITfThreadFocusSinkVtbl,
    comp_sink_vtbl: *const ITfCompositionSinkVtbl,
    ref_count: AtomicU32,
    state: Mutex<TipRuntimeState>,
}

impl HalfcutTipService {
    pub fn new_boxed_with_backend(backend: Box<dyn TransportBackend + Send>) -> *mut Self {
        DLL_REF_COUNT.fetch_add(1, Ordering::Relaxed);
        let client_id = NEXT_CLIENT_COOKIE.fetch_add(1, Ordering::Relaxed);
        Box::into_raw(Box::new(Self {
            tip_ex_vtbl: &TIP_EX_VTBL,
            key_sink_vtbl: &KEY_EVENT_SINK_VTBL,
            focus_sink_vtbl: &THREAD_FOCUS_SINK_VTBL,
            comp_sink_vtbl: &COMPOSITION_SINK_VTBL,
            ref_count: AtomicU32::new(1),
            state: Mutex::new(TipRuntimeState {
                controller: TsfTipController::new(client_id, backend),
                ctrl_double_tap: CtrlDoubleTapDetector::new(),
                thread_mgr: ptr::null_mut(),
                tid: TF_CLIENTID_NULL,
                focus_sink_cookie: TF_INVALID_COOKIE,
                key_sink_advised: false,
                composition: ptr::null_mut(),
                last_caret_rect: ScreenRect::new(100, 100, 102, 124),
                last_popup_layout: None,
                pending_teach: None,
                #[cfg(target_os = "windows")]
                popup_window: None,
                #[cfg(target_os = "windows")]
                teach_window: None,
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

unsafe extern "system" fn tip_activate(
    this: *mut c_void,
    ptim: *mut ITfThreadMgr,
    tid: TfClientId,
) -> HRESULT {
    unsafe { tip_activate_ex(this, ptim, tid, 0) }
}

unsafe extern "system" fn tip_activate_ex(
    this: *mut c_void,
    ptim: *mut ITfThreadMgr,
    tid: TfClientId,
    _dw_flags: DWORD,
) -> HRESULT {
    if this.is_null() || ptim.is_null() {
        return E_POINTER;
    }
    let outer = this as *mut HalfcutTipService;
    // Probe / launch halfcutd.exe on a detached background worker thread so ActivateEx never
    // blocks the host application's GUI message thread.
    ensure_daemon_running_async(current_dll_path());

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

    // IMPORTANT: Never hold `svc.state.lock()` across `AdviseKeyEventSink` or `AdviseSink`.
    // Windows `msctf.dll` synchronously calls `ITfKeyEventSink::OnSetFocus(TRUE)` on the
    // calling thread before `AdviseKeyEventSink` returns; holding a non-reentrant `Mutex`
    // (`SRWLOCK`) here would permanently deadlock every host application on IME switch.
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

    let Ok(mut guard) = svc.state.lock() else {
        unsafe {
            com_release(ptim as *mut c_void);
        }
        return E_FAIL;
    };
    guard.thread_mgr = ptim;
    guard.tid = tid;
    guard.key_sink_advised = key_advised;
    guard.focus_sink_cookie = focus_cookie;
    drop(guard);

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
    let popup = guard.popup_window.take();
    #[cfg(target_os = "windows")]
    let teach_win = guard.teach_window.take();
    let pending_teach = guard.pending_teach.take();
    guard.ctrl_double_tap.reset();
    guard.last_popup_layout = None;

    let comp = std::mem::replace(&mut guard.composition, ptr::null_mut());
    let ptim = std::mem::replace(&mut guard.thread_mgr, ptr::null_mut());
    let tid = std::mem::replace(&mut guard.tid, TF_CLIENTID_NULL);
    let cookie = std::mem::replace(&mut guard.focus_sink_cookie, TF_INVALID_COOKIE);
    let key_advised = std::mem::replace(&mut guard.key_sink_advised, false);
    let _ = guard.controller.abort_local_only();
    drop(guard);
    drop(pending_teach);

    #[cfg(target_os = "windows")]
    if let Some(mut twin) = teach_win {
        twin.hide();
        drop(twin);
    }

    #[cfg(target_os = "windows")]
    if let Some(mut win) = popup {
        win.hide();
        drop(win);
    }

    if !comp.is_null() {
        unsafe {
            com_release(comp as *mut c_void);
        }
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
    #[cfg(target_os = "windows")]
    let mut popup = None;
    if let Ok(mut guard) = svc.state.lock() {
        if guard.controller.is_composing() {
            let _ = guard.controller.on_set_focus(false);
        } else {
            let _ = guard.controller.abort_local_only();
        }
        guard.last_popup_layout = None;
        #[cfg(target_os = "windows")]
        {
            popup = guard.popup_window.take();
        }
    }
    #[cfg(target_os = "windows")]
    if let Some(mut win) = popup {
        win.hide();
        if let Ok(mut guard) = svc.state.lock()
            && !guard.thread_mgr.is_null()
            && guard.popup_window.is_none()
        {
            guard.popup_window = Some(win);
        }
    }
    S_OK
}

unsafe extern "system" fn key_sink_on_test_key_down(
    this: *mut c_void,
    _pic: *mut ITfContext,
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
    let ch = translate_vk_to_ascii_char(vk, lparam, mods);
    let eat = svc
        .state
        .lock()
        .map(|mut g| {
            let composing = g.controller.is_composing();
            let teach_open = g.pending_teach.is_some();
            if g.ctrl_double_tap.on_test_key_down(
                vk,
                is_repeat,
                mods,
                composing,
                teach_open,
                std::time::Instant::now(),
            ) {
                return true;
            }
            g.controller.on_test_key_down_with_char(vk, mods, ch)
        })
        .unwrap_or(false);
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
    let outer = unsafe { HalfcutTipService::from_key_sink(this) };
    let svc = unsafe { &*outer };
    let ch = translate_vk_to_ascii_char(vk, lparam, mods);

    let (eat, actions, open_teach, tid, fallback_tm) = match svc.state.lock() {
        Ok(mut g) => {
            if g.pending_teach.is_none()
                && g.ctrl_double_tap
                    .consume_armed_on_key_down(vk, std::time::Instant::now())
                && let Some((snap, act)) = g.controller.begin_teach_popup()
            {
                let tm = if !g.thread_mgr.is_null() {
                    unsafe {
                        com_add_ref(g.thread_mgr as *mut c_void);
                    }
                    g.thread_mgr
                } else {
                    ptr::null_mut()
                };
                (true, act, Some(snap), g.tid, tm)
            } else {
                let (e, a) = g.controller.on_key_down_with_char(vk, mods, ch);
                let tm = if pic.is_null() && !a.is_empty() && !g.thread_mgr.is_null() {
                    unsafe {
                        com_add_ref(g.thread_mgr as *mut c_void);
                    }
                    g.thread_mgr
                } else {
                    ptr::null_mut()
                };
                (e, a, None, g.tid, tm)
            }
        }
        Err(_) => (false, Vec::new(), None, TF_CLIENTID_NULL, ptr::null_mut()),
    };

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
                crate::teach_ui::win32_teach::query_focus_and_foreground_hwnds();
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
                open_win32_teach_popup_now(outer);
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
    #[cfg(target_os = "windows")]
    let mut popup = None;
    #[cfg(target_os = "windows")]
    let mut teach_win = None;
    let mut dropped_teach = None;
    if let Ok(mut guard) = svc.state.lock() {
        guard.ctrl_double_tap.reset();
        dropped_teach = guard.pending_teach.take();
        if guard.controller.is_composing() {
            let _ = guard.controller.on_set_focus(false);
        } else {
            let _ = guard.controller.abort_local_only();
        }
        guard.last_popup_layout = None;
        #[cfg(target_os = "windows")]
        {
            popup = guard.popup_window.take();
            teach_win = guard.teach_window.take();
        }
    }
    drop(dropped_teach);
    #[cfg(target_os = "windows")]
    if let Some(mut twin) = teach_win {
        twin.hide();
        if let Ok(mut guard) = svc.state.lock()
            && !guard.thread_mgr.is_null()
            && guard.teach_window.is_none()
        {
            guard.teach_window = Some(twin);
        }
    }
    #[cfg(target_os = "windows")]
    if let Some(mut win) = popup {
        win.hide();
        if let Ok(mut guard) = svc.state.lock()
            && !guard.thread_mgr.is_null()
            && guard.popup_window.is_none()
        {
            guard.popup_window = Some(win);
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
    #[cfg(target_os = "windows")]
    let mut popup = None;
    if let Ok(mut guard) = svc.state.lock() {
        comp_to_release = std::mem::replace(&mut guard.composition, ptr::null_mut());
        if guard.controller.is_composing() {
            let _ = guard.controller.on_set_focus(false);
        } else {
            let _ = guard.controller.abort_local_only();
        }
        guard.last_popup_layout = None;
        #[cfg(target_os = "windows")]
        {
            popup = guard.popup_window.take();
        }
    }
    if !comp_to_release.is_null() {
        unsafe {
            com_release(comp_to_release as *mut c_void);
        }
    }
    #[cfg(target_os = "windows")]
    if let Some(mut win) = popup {
        win.hide();
        if let Ok(mut guard) = svc.state.lock()
            && !guard.thread_mgr.is_null()
            && guard.popup_window.is_none()
        {
            guard.popup_window = Some(win);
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

unsafe fn set_range_text_and_move_caret(
    pic: *mut ITfContext,
    ec: TfEditCookie,
    range: *mut ITfRange,
    text: &str,
    out_caret_rect: &mut ScreenRect,
) {
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let ptr_w = if utf16.is_empty() {
        ptr::null()
    } else {
        utf16.as_ptr()
    };
    unsafe {
        let _ =
            ((*(*range).lp_vtbl).set_text)(range as *mut c_void, ec, 0, ptr_w, utf16.len() as i32);
    }

    // Query caret screen coordinates from ITfContextView::GetTextExt.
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

    // Clone & collapse to end so the host app's caret tracks the end of the text.
    let mut sel_range: *mut ITfRange = ptr::null_mut();
    if unsafe { ((*(*range).lp_vtbl).clone_range)(range as *mut c_void, &mut sel_range) } >= 0
        && !sel_range.is_null()
    {
        unsafe {
            let _ = ((*(*sel_range).lp_vtbl).collapse)(sel_range as *mut c_void, ec, TF_ANCHOR_END);
            let sel = TF_SELECTION {
                range: sel_range,
                style: TF_SELECTIONSTYLE {
                    ase: TF_AE_NONE,
                    fInterimChar: 0,
                },
            };
            let _ = ((*(*pic).lp_vtbl).set_selection)(pic as *mut c_void, ec, 1, &sel);
            com_release(sel_range as *mut c_void);
        }
    }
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
        ctrl_composing,
        ctrl_selecting,
        forced_mode,
        had_last_popup,
    ) = match svc.state.lock() {
        Ok(mut guard) => (
            std::mem::replace(&mut guard.composition, ptr::null_mut()),
            guard.last_caret_rect,
            guard.controller.is_composing(),
            guard.controller.is_selecting(),
            guard.controller.active_forced_mode(),
            guard.last_popup_layout.is_some(),
        ),
        Err(_) => return E_FAIL,
    };

    let mut popup_change: Option<Option<CandidatePopupLayout>> = None;

    for action in actions {
        match action {
            TsfEditAction::StartComposition => unsafe {
                start_tsf_composition_if_needed(es.tip, es.context, ec, &mut active_comp);
            },
            TsfEditAction::UpdateCompositionText { text, .. } => unsafe {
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
                            &mut caret_rect,
                        );
                        com_release(range as *mut c_void);
                    }
                }
            },
            TsfEditAction::EndCompositionCommit { text } => unsafe {
                let mut wrote_ok = false;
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
                            &mut caret_rect,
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
                        // Refresh `caret_rect` from the preedit range BEFORE clearing text to `""`
                        // so side popups (`Ctrl` double-tap) anchor cleanly beside the preedit!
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
                        set_range_text_and_move_caret(es.context, ec, range, "", &mut dummy_rect);
                        com_release(range as *mut c_void);
                    }
                    let _ = ((*(*comp).lp_vtbl).end_composition)(comp as *mut c_void, ec);
                    com_release(comp as *mut c_void);
                }
            },
            TsfEditAction::UpdateCandidatePopup {
                visible,
                items,
                selected,
            } => {
                if visible && !items.is_empty() {
                    #[cfg(target_os = "windows")]
                    let (work_area, dpi) =
                        crate::win32_theme::win32_gdi::query_work_area_and_dpi_for_rect(
                            caret_rect,
                            ptr::null_mut(),
                        );
                    #[cfg(not(target_os = "windows"))]
                    let (work_area, dpi) = (
                        ScreenRect::new(0, 0, 1920, 1080),
                        crate::win32_theme::BASE_DPI,
                    );

                    let layout = CandidatePopupLayout::compute_with_dpi(
                        caret_rect, work_area, &items, selected, dpi,
                    )
                    .map(|l| l.with_active_mode(forced_mode));
                    popup_change = Some(layout);
                } else {
                    popup_change = Some(None);
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    if !es.open_teach_after {
        if ctrl_composing && !ctrl_selecting && forced_mode != ForcedModeBadge::Auto {
            let (work_area, dpi) = crate::win32_theme::win32_gdi::query_work_area_and_dpi_for_rect(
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

    #[cfg(target_os = "windows")]
    let mut popup_win = None;
    let mut still_active = false;

    if let Ok(mut guard) = svc.state.lock() {
        guard.last_caret_rect = caret_rect;
        if let Some(ref new_layout) = popup_change {
            guard.last_popup_layout.clone_from(new_layout);
        }
        still_active = !guard.thread_mgr.is_null();
        if still_active && guard.composition.is_null() {
            guard.composition = active_comp;
            active_comp = ptr::null_mut();
        }
        #[cfg(target_os = "windows")]
        if popup_change.is_some() {
            popup_win = guard.popup_window.take();
        }
    }

    if !active_comp.is_null() {
        unsafe {
            com_release(active_comp as *mut c_void);
        }
    }

    #[cfg(target_os = "windows")]
    if let Some(change) = popup_change {
        match change {
            Some(lay) if still_active => {
                let mut win = popup_win.unwrap_or_else(|| {
                    let hinst = win_reg::resolve_dll_hinstance();
                    crate::candidate_ui::win32_popup::Win32CandidateWindow::with_action_callback(
                        hinst,
                        Some(on_win32_candidate_popup_action),
                        es.tip as *mut c_void,
                    )
                });
                win.show_layout(&lay);
                if let Ok(mut guard) = svc.state.lock()
                    && !guard.thread_mgr.is_null()
                    && guard.popup_window.is_none()
                {
                    guard.popup_window = Some(win);
                }
            }
            _ => {
                if let Some(mut win) = popup_win {
                    win.hide();
                    if let Ok(mut guard) = svc.state.lock()
                        && !guard.thread_mgr.is_null()
                        && guard.popup_window.is_none()
                    {
                        guard.popup_window = Some(win);
                    }
                }
            }
        }
    }
    #[cfg(target_os = "windows")]
    if es.open_teach_after && still_active {
        unsafe {
            open_win32_teach_popup_now(es.tip);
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
unsafe fn on_win32_candidate_popup_action(ctx: *mut c_void, wire_key: halfcut_ipc::WireKey) {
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
unsafe fn open_win32_teach_popup_now(outer: *mut HalfcutTipService) {
    if outer.is_null() {
        return;
    }
    let svc = unsafe { &*outer };
    let (snap, caret_raw, prev_popup, host_hwnd, mut teach_win, active) = match svc.state.lock() {
        Ok(mut g) => {
            let Some(ref p) = g.pending_teach else {
                return;
            };
            (
                p.snapshot.clone(),
                g.last_caret_rect,
                g.last_popup_layout.clone(),
                p.host_focus_hwnd,
                g.teach_window.take(),
                !g.thread_mgr.is_null(),
            )
        }
        Err(_) => return,
    };
    if !active {
        return;
    }
    let caret = crate::teach_ui::win32_teach::resolve_best_caret_rect(caret_raw, host_hwnd);
    let (work_area, dpi) =
        crate::win32_theme::win32_gdi::query_work_area_and_dpi_for_rect(caret, host_hwnd);
    let layout = TeachPopupLayout::compute_for_session(
        caret,
        prev_popup.as_ref(),
        work_area,
        &snap.raw_keys,
        &snap.initial_surface,
        dpi,
    );

    let mut win = teach_win.take().unwrap_or_else(|| {
        let hinst = win_reg::resolve_dll_hinstance();
        crate::teach_ui::win32_teach::Win32TeachWindow::new(
            hinst,
            on_win32_teach_popup_event,
            outer as *mut c_void,
        )
    });
    win.show(&layout, &snap.initial_surface);

    if let Ok(mut g) = svc.state.lock() {
        if !g.thread_mgr.is_null() && g.teach_window.is_none() {
            g.teach_window = Some(win);
        } else {
            win.hide();
        }
    }
}

#[cfg(target_os = "windows")]
unsafe fn on_win32_teach_popup_event(ctx: *mut c_void, event: TeachPopupEvent) {
    if ctx.is_null() {
        return;
    }
    let outer = ctx as *mut HalfcutTipService;
    let svc = unsafe { &*outer };

    let (pending_opt, mut popup_win, tid, ptim) = match svc.state.lock() {
        Ok(mut g) => {
            g.ctrl_double_tap.reset();
            let p = g.pending_teach.take();
            let pw = g.popup_window.take();
            let tm = if !g.thread_mgr.is_null() {
                unsafe {
                    com_add_ref(g.thread_mgr as *mut c_void);
                }
                g.thread_mgr
            } else {
                ptr::null_mut()
            };
            (p, pw, g.tid, tm)
        }
        Err(_) => return,
    };

    if let Some(mut pw) = popup_win.take() {
        pw.hide();
        if let Ok(mut g) = svc.state.lock()
            && !g.thread_mgr.is_null()
            && g.popup_window.is_none()
        {
            g.popup_window = Some(pw);
        }
    }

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
            crate::teach_ui::win32_teach::restore_host_window_focus(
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
            crate::teach_ui::win32_teach::restore_host_window_focus(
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
                crate::teach_ui::win32_teach::send_unicode_text_via_sendinput(&final_text);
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
