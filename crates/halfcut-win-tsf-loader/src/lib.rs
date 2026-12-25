//! Two-tier zero-dependency hot-swapping Windows TSF proxy loader (`halfcut_tsf_loader.dll`).
//!
//! Windows `msctf.dll` caches the registered `ITfTextInputProcessor` COM pointer for the lifetime
//! of every open GUI thread and only scans `HKLM\Software\Microsoft\CTF\TIP` at process startup.
//! Registering this thin standalone proxy loader under Halfcut's permanent `CLSID_HALFCUT_TIP`
//! lets open desktop applications (`zen.exe`, `WindowsTerminal.exe`, `explorer.exe`, browsers,
//! editors) hot-swap side-by-side `<InstallRoot>\tsf\<slot>\halfcut_win_tsf.dll` builds live in
//! memory on window focus (`ITfThreadFocusSink::OnSetThreadFocus`) or re-activation whenever
//! `current_slot.txt` advances, with zero application restarts and zero `Win + Space` churn.

#![allow(clippy::upper_case_acronyms, non_camel_case_types, non_snake_case)]

use std::ffi::c_void;
use std::mem::offset_of;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Mutex;
#[cfg(target_os = "windows")]
use std::sync::atomic::AtomicPtr;
use std::sync::atomic::{AtomicU32, Ordering};

pub type HRESULT = i32;
pub type BOOL = i32;
pub type ULONG = u32;
pub type DWORD = u32;
pub type WORD = u16;
pub type TfClientId = u32;

pub const S_OK: HRESULT = 0;
pub const S_FALSE: HRESULT = 1;
pub const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
pub const E_POINTER: HRESULT = 0x8000_4003_u32 as i32;
pub const E_FAIL: HRESULT = 0x8000_4005_u32 as i32;
pub const CLASS_E_NOAGGREGATION: HRESULT = 0x8004_0110_u32 as i32;
pub const CLASS_E_CLASSNOTAVAILABLE: HRESULT = 0x8004_0111_u32 as i32;
pub const SELFREG_E_CLASS: HRESULT = 0x8004_0201_u32 as i32;

pub const TF_CLIENTID_NULL: TfClientId = 0;
pub const TF_INVALID_COOKIE: DWORD = 0xFFFF_FFFF;

pub const HALFCUT_DLL_NAME: &str = "halfcut_win_tsf.dll";
pub const HALFCUT_TIP_NAME: &str = "Halfcut Japanese IME";
pub const HALFCUT_LANGID_JA_JP: WORD = 0x0411;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

impl Guid {
    pub const fn new(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Self {
        Self {
            data1,
            data2,
            data3,
            data4,
        }
    }

    pub fn to_windows_guid_string(&self) -> String {
        format!(
            "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
            self.data1,
            self.data2,
            self.data3,
            self.data4[0],
            self.data4[1],
            self.data4[2],
            self.data4[3],
            self.data4[4],
            self.data4[5],
            self.data4[6],
            self.data4[7],
        )
    }
}

pub const CLSID_HALFCUT_TIP: Guid = Guid::new(
    0x7A4C_5E10,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x11, 0x48, 0x61, 0x6C, 0x66, 0x01],
);

pub const GUID_HALFCUT_PROFILE: Guid = Guid::new(
    0x7A4C_5E10,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x11, 0x48, 0x61, 0x6C, 0x66, 0x02],
);

pub const fn tip_clsid_for_semver(major: u8, minor: u8, patch: u8) -> Guid {
    Guid::new(
        0x7A4C_5E10,
        0x9B31,
        0x4F2D,
        [0xA8, 0x62, 0x48, 0x61, 0x6C, major, minor, patch],
    )
}

pub const IID_IUNKNOWN: Guid = Guid::new(
    0x0000_0000,
    0x0000,
    0x0000,
    [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);
pub const IID_ICLASS_FACTORY: Guid = Guid::new(
    0x0000_0001,
    0x0000,
    0x0000,
    [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);
pub const IID_ITF_TEXT_INPUT_PROCESSOR: Guid = Guid::new(
    0xAA80_E7F7,
    0x2021,
    0x11D2,
    [0x93, 0xE0, 0x00, 0x60, 0xB0, 0x67, 0xB8, 0x6E],
);
pub const IID_ITF_TEXT_INPUT_PROCESSOR_EX: Guid = Guid::new(
    0x6E4E_2102,
    0xF9CD,
    0x433D,
    [0xB4, 0x96, 0x30, 0x3C, 0xE0, 0x3A, 0x65, 0x07],
);
pub const IID_ITF_THREAD_MGR: Guid = Guid::new(
    0xAA80_E801,
    0x2021,
    0x11D2,
    [0x93, 0xE0, 0x00, 0x60, 0xB0, 0x67, 0xB8, 0x6E],
);
pub const IID_ITF_SOURCE: Guid = Guid::new(
    0x4EA4_8A35,
    0x60AE,
    0x446F,
    [0x8F, 0xD6, 0xE6, 0xA8, 0xD8, 0x24, 0x59, 0xF7],
);
pub const IID_ITF_THREAD_FOCUS_SINK: Guid = Guid::new(
    0xC0F1_DB0C,
    0x3A20,
    0x405C,
    [0xA3, 0x03, 0x96, 0xB6, 0x01, 0x0A, 0x88, 0x5F],
);

#[repr(C)]
pub struct IUnknownVtbl {
    pub query_interface: unsafe extern "system" fn(
        this: *mut c_void,
        riid: *const Guid,
        ppv_object: *mut *mut c_void,
    ) -> HRESULT,
    pub add_ref: unsafe extern "system" fn(this: *mut c_void) -> ULONG,
    pub release: unsafe extern "system" fn(this: *mut c_void) -> ULONG,
}

#[repr(C)]
pub struct IClassFactoryVtbl {
    pub base: IUnknownVtbl,
    pub create_instance: unsafe extern "system" fn(
        this: *mut c_void,
        p_unk_outer: *mut c_void,
        riid: *const Guid,
        ppv_object: *mut *mut c_void,
    ) -> HRESULT,
    pub lock_server: unsafe extern "system" fn(this: *mut c_void, f_lock: BOOL) -> HRESULT,
}

#[repr(C)]
pub struct ITfThreadMgrVtbl {
    pub base: IUnknownVtbl,
    pub _methods: [*const c_void; 11],
}
unsafe impl Sync for ITfThreadMgrVtbl {}

#[repr(C)]
pub struct ITfThreadMgr {
    pub lp_vtbl: *const ITfThreadMgrVtbl,
}

#[repr(C)]
pub struct ITfTextInputProcessorVtbl {
    pub base: IUnknownVtbl,
    pub activate: unsafe extern "system" fn(
        this: *mut c_void,
        ptim: *mut ITfThreadMgr,
        tid: TfClientId,
    ) -> HRESULT,
    pub deactivate: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
}

#[repr(C)]
pub struct ITfTextInputProcessorExVtbl {
    pub base: ITfTextInputProcessorVtbl,
    pub activate_ex: unsafe extern "system" fn(
        this: *mut c_void,
        ptim: *mut ITfThreadMgr,
        tid: TfClientId,
        dw_flags: DWORD,
    ) -> HRESULT,
}

#[repr(C)]
pub struct ITfTextInputProcessorEx {
    pub lp_vtbl: *const ITfTextInputProcessorExVtbl,
}

#[repr(C)]
pub struct ITfThreadFocusSinkVtbl {
    pub base: IUnknownVtbl,
    pub on_set_thread_focus: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
    pub on_kill_thread_focus: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
}

#[repr(C)]
pub struct ITfSourceVtbl {
    pub base: IUnknownVtbl,
    pub advise_sink: unsafe extern "system" fn(
        this: *mut c_void,
        riid: *const Guid,
        punk: *mut c_void,
        pdw_cookie: *mut DWORD,
    ) -> HRESULT,
    pub unadvise_sink: unsafe extern "system" fn(this: *mut c_void, dw_cookie: DWORD) -> HRESULT,
}

#[repr(C)]
pub struct ITfSource {
    pub lp_vtbl: *const ITfSourceVtbl,
}

unsafe fn com_query_interface(unk: *mut c_void, riid: &Guid) -> Result<*mut c_void, HRESULT> {
    if unk.is_null() {
        return Err(E_POINTER);
    }
    let vtbl = unsafe { &**(unk as *const *const IUnknownVtbl) };
    let mut out: *mut c_void = ptr::null_mut();
    let hr = unsafe { (vtbl.query_interface)(unk, riid, &mut out) };
    if hr >= 0 && !out.is_null() {
        Ok(out)
    } else {
        Err(if hr < 0 { hr } else { E_NOINTERFACE })
    }
}

unsafe fn com_add_ref(unk: *mut c_void) {
    if !unk.is_null() {
        let vtbl = unsafe { &**(unk as *const *const IUnknownVtbl) };
        unsafe {
            (vtbl.add_ref)(unk);
        }
    }
}

unsafe fn com_release(unk: *mut c_void) {
    if !unk.is_null() {
        let vtbl = unsafe { &**(unk as *const *const IUnknownVtbl) };
        unsafe {
            (vtbl.release)(unk);
        }
    }
}

pub static LOADER_DLL_REF_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(target_os = "windows")]
static LOADER_HINSTANCE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

pub fn active_loader_ref_count() -> u32 {
    LOADER_DLL_REF_COUNT.load(Ordering::Acquire)
}

/// Returns the architecture subdirectory name under `tsf\<slot>\` for the current build target.
pub const fn current_arch_subdir() -> &'static str {
    if cfg!(target_arch = "x86") {
        "x86"
    } else if cfg!(target_arch = "x86_64") {
        "x64"
    } else if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        ""
    }
}

fn find_slot_dll(slot_dir: &Path, arch_subdir: &str) -> Option<PathBuf> {
    if !arch_subdir.is_empty() {
        let arch_candidate = slot_dir.join(arch_subdir).join(HALFCUT_DLL_NAME);
        if arch_candidate.is_file() {
            return Some(arch_candidate);
        }
    }
    let flat_candidate = slot_dir.join(HALFCUT_DLL_NAME);
    if flat_candidate.is_file() {
        return Some(flat_candidate);
    }
    None
}

/// Resolves the active side-by-side TSF implementation slot name (e.g. `"0.1.20-a1b2c3d4"`)
/// under `install_root` for an explicit `arch_subdir` (`"x64"`, `"x86"`, `"arm64"`),
/// preferring `tsf\<slot>\<arch>\halfcut_win_tsf.dll` with fallback to `tsf\<slot>\halfcut_win_tsf.dll`.
pub fn resolve_target_slot_for_arch(
    install_root: &Path,
    arch_subdir: &str,
) -> Option<(String, PathBuf)> {
    let slot_txt = install_root.join("current_slot.txt");
    if let Ok(raw) = std::fs::read_to_string(&slot_txt) {
        let slot = raw.trim();
        if !slot.is_empty()
            && let Some(candidate) = find_slot_dll(&install_root.join("tsf").join(slot), arch_subdir)
        {
            return Some((slot.to_owned(), candidate));
        }
    }

    let tsf_dir = install_root.join("tsf");
    let entries = std::fs::read_dir(&tsf_dir).ok()?;
    let mut best: Option<(String, PathBuf)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some(dll) = find_slot_dll(&path, arch_subdir) {
            match &best {
                Some((prev_name, _)) if prev_name.as_str() >= name => {}
                _ => best = Some((name.to_owned(), dll)),
            }
        }
    }
    best
}

/// Resolves the active side-by-side TSF implementation slot name for the current target architecture.
pub fn resolve_target_slot(install_root: &Path) -> Option<(String, PathBuf)> {
    resolve_target_slot_for_arch(install_root, current_arch_subdir())
}

/// Represents a previously deactivated slot DLL whose `DllCanUnloadNow()` has not yet returned `S_OK`.
struct RetiredModule {
    module_handle: *mut c_void,
    can_unload_fn: Option<unsafe fn(*mut c_void) -> bool>,
    release_module_fn: Option<unsafe fn(*mut c_void)>,
}

unsafe impl Send for RetiredModule {}

impl RetiredModule {
    /// Checks `DllCanUnloadNow() == S_OK` before freeing the module.
    /// Returns `None` if freed safely, or `Some(self)` if references are still live.
    unsafe fn try_unload(mut self) -> Option<Self> {
        if self.module_handle.is_null() {
            return None;
        }
        let can_unload = match self.can_unload_fn {
            Some(check) => unsafe { check(self.module_handle) },
            None => true,
        };
        if can_unload {
            if let Some(free_fn) = self.release_module_fn {
                unsafe {
                    free_fn(self.module_handle);
                }
            }
            self.module_handle = ptr::null_mut();
            None
        } else {
            Some(self)
        }
    }
}

static PROCESS_RETIRED_MODULES: Mutex<Vec<RetiredModule>> = Mutex::new(Vec::new());

fn reap_retired_vec(list: &mut Vec<RetiredModule>) {
    let drained = std::mem::take(list);
    for retired in drained {
        if let Some(still_busy) = unsafe { retired.try_unload() } {
            list.push(still_busy);
        }
    }
}

pub fn reap_process_retired_modules() {
    if let Ok(mut global) = PROCESS_RETIRED_MODULES.lock() {
        reap_retired_vec(&mut global);
    }
}

fn park_process_retired(module: RetiredModule) {
    if let Some(still_busy) = unsafe { module.try_unload() }
        && let Ok(mut global) = PROCESS_RETIRED_MODULES.lock()
    {
        global.push(still_busy);
    }
}

/// Owns a dynamically loaded `ITfTextInputProcessorEx` implementation instance and its backing module.
pub struct LoadedInnerTip {
    pub tip_ex: *mut ITfTextInputProcessorEx,
    pub module_handle: *mut c_void,
    can_unload_fn: Option<unsafe fn(*mut c_void) -> bool>,
    release_module_fn: Option<unsafe fn(*mut c_void)>,
}

unsafe impl Send for LoadedInnerTip {}

impl LoadedInnerTip {
    /// Creates a `LoadedInnerTip` from a raw `ITfTextInputProcessorEx` COM pointer and optional module handle.
    ///
    /// # Safety
    /// `tip_ex` must be a valid non-null owned COM reference supporting `ITfTextInputProcessorEx`.
    pub unsafe fn new(
        tip_ex: *mut ITfTextInputProcessorEx,
        module_handle: *mut c_void,
        release_module_fn: Option<unsafe fn(*mut c_void)>,
    ) -> Self {
        Self {
            tip_ex,
            module_handle,
            can_unload_fn: None,
            release_module_fn,
        }
    }

    /// Creates a `LoadedInnerTip` with an explicit `DllCanUnloadNow` gate checked before calling `release_module_fn`.
    ///
    /// # Safety
    /// `tip_ex` must be a valid non-null owned COM reference supporting `ITfTextInputProcessorEx`.
    pub unsafe fn new_with_unload_check(
        tip_ex: *mut ITfTextInputProcessorEx,
        module_handle: *mut c_void,
        can_unload_fn: Option<unsafe fn(*mut c_void) -> bool>,
        release_module_fn: Option<unsafe fn(*mut c_void)>,
    ) -> Self {
        Self {
            tip_ex,
            module_handle,
            can_unload_fn,
            release_module_fn,
        }
    }

    unsafe fn activate_ex(
        &self,
        ptim: *mut ITfThreadMgr,
        tid: TfClientId,
        flags: DWORD,
    ) -> HRESULT {
        if self.tip_ex.is_null() {
            return E_FAIL;
        }
        unsafe {
            ((*(*self.tip_ex).lp_vtbl).activate_ex)(self.tip_ex as *mut c_void, ptim, tid, flags)
        }
    }

    unsafe fn deactivate_and_retire(mut self) -> Option<RetiredModule> {
        if !self.tip_ex.is_null() {
            let ptr_raw = self.tip_ex as *mut c_void;
            unsafe {
                let _ = ((*(*self.tip_ex).lp_vtbl).base.deactivate)(ptr_raw);
                com_release(ptr_raw);
            }
            self.tip_ex = ptr::null_mut();
        }
        let hmod = std::mem::replace(&mut self.module_handle, ptr::null_mut());
        if hmod.is_null() {
            return None;
        }
        let retired = RetiredModule {
            module_handle: hmod,
            can_unload_fn: self.can_unload_fn.take(),
            release_module_fn: self.release_module_fn.take(),
        };
        unsafe { retired.try_unload() }
    }
}

impl Drop for LoadedInnerTip {
    fn drop(&mut self) {
        if !self.tip_ex.is_null() {
            unsafe {
                com_release(self.tip_ex as *mut c_void);
            }
            self.tip_ex = ptr::null_mut();
        }
        let hmod = std::mem::replace(&mut self.module_handle, ptr::null_mut());
        if !hmod.is_null() {
            let retired = RetiredModule {
                module_handle: hmod,
                can_unload_fn: self.can_unload_fn.take(),
                release_module_fn: self.release_module_fn.take(),
            };
            park_process_retired(retired);
        }
    }
}

pub trait SlotLoaderBackend: Send + Sync {
    fn install_root(&self) -> PathBuf;
    fn load_inner_tip(&self, slot: &str, dll_path: &Path) -> Result<LoadedInnerTip, HRESULT>;
}

struct LoaderRuntimeState {
    backend: Box<dyn SlotLoaderBackend>,
    thread_mgr: *mut ITfThreadMgr,
    tid: TfClientId,
    activate_flags: DWORD,
    focus_cookie: DWORD,
    loaded_slot: String,
    inner: Option<LoadedInnerTip>,
    retired: Vec<RetiredModule>,
}

impl Drop for LoaderRuntimeState {
    fn drop(&mut self) {
        let remaining = std::mem::take(&mut self.retired);
        for mod_entry in remaining {
            park_process_retired(mod_entry);
        }
    }
}

unsafe impl Send for LoaderRuntimeState {}

#[repr(C)]
pub struct LoaderTipProxy {
    tip_ex_vtbl: *const ITfTextInputProcessorExVtbl,
    focus_sink_vtbl: *const ITfThreadFocusSinkVtbl,
    ref_count: AtomicU32,
    state: Mutex<LoaderRuntimeState>,
}

static LOADER_TIP_EX_VTBL: ITfTextInputProcessorExVtbl = ITfTextInputProcessorExVtbl {
    base: ITfTextInputProcessorVtbl {
        base: IUnknownVtbl {
            query_interface: loader_tip_qi,
            add_ref: loader_tip_add_ref,
            release: loader_tip_release,
        },
        activate: loader_tip_activate,
        deactivate: loader_tip_deactivate,
    },
    activate_ex: loader_tip_activate_ex,
};

static LOADER_FOCUS_SINK_VTBL: ITfThreadFocusSinkVtbl = ITfThreadFocusSinkVtbl {
    base: IUnknownVtbl {
        query_interface: loader_focus_qi,
        add_ref: loader_focus_add_ref,
        release: loader_focus_release,
    },
    on_set_thread_focus: loader_focus_on_set,
    on_kill_thread_focus: loader_focus_on_kill,
};

impl LoaderTipProxy {
    pub fn new_boxed_with_backend(backend: Box<dyn SlotLoaderBackend>) -> *mut Self {
        LOADER_DLL_REF_COUNT.fetch_add(1, Ordering::Relaxed);
        Box::into_raw(Box::new(Self {
            tip_ex_vtbl: &LOADER_TIP_EX_VTBL,
            focus_sink_vtbl: &LOADER_FOCUS_SINK_VTBL,
            ref_count: AtomicU32::new(1),
            state: Mutex::new(LoaderRuntimeState {
                backend,
                thread_mgr: ptr::null_mut(),
                tid: TF_CLIENTID_NULL,
                activate_flags: 0,
                focus_cookie: TF_INVALID_COOKIE,
                loaded_slot: String::new(),
                inner: None,
                retired: Vec::new(),
            }),
        }))
    }

    pub fn loaded_slot_name(&self) -> Option<String> {
        self.state.lock().ok().and_then(|g| {
            if g.loaded_slot.is_empty() {
                None
            } else {
                Some(g.loaded_slot.clone())
            }
        })
    }

    pub fn retired_module_count(&self) -> usize {
        self.state.lock().map(|g| g.retired.len()).unwrap_or(0)
    }

    pub fn try_reap_retired(&self) {
        if let Ok(mut g) = self.state.lock() {
            reap_retired_vec(&mut g.retired);
        }
        reap_process_retired_modules();
    }

    #[inline]
    unsafe fn from_focus_sink(this: *mut c_void) -> *mut Self {
        unsafe { (this as *mut u8).sub(offset_of!(Self, focus_sink_vtbl)) as *mut Self }
    }

    #[inline]
    fn focus_sink_ptr(this: *mut Self) -> *mut c_void {
        unsafe { (&raw mut (*this).focus_sink_vtbl) as *mut c_void }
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
        } else if iid == IID_ITF_THREAD_FOCUS_SINK {
            Self::focus_sink_ptr(outer)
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
        let proxy = unsafe { &*outer };
        proxy.ref_count.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe fn release_outer(outer: *mut Self) -> ULONG {
        let proxy = unsafe { &*outer };
        let prev = proxy.ref_count.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            unsafe {
                let _ = loader_tip_deactivate(outer as *mut c_void);
                drop(Box::from_raw(outer));
            }
            LOADER_DLL_REF_COUNT.fetch_sub(1, Ordering::Release);
        }
        prev.saturating_sub(1)
    }
}

unsafe extern "system" fn loader_tip_qi(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> HRESULT {
    unsafe { LoaderTipProxy::qi_outer(this as *mut LoaderTipProxy, riid, ppv) }
}
unsafe extern "system" fn loader_tip_add_ref(this: *mut c_void) -> ULONG {
    unsafe { LoaderTipProxy::add_ref_outer(this as *mut LoaderTipProxy) }
}
unsafe extern "system" fn loader_tip_release(this: *mut c_void) -> ULONG {
    unsafe { LoaderTipProxy::release_outer(this as *mut LoaderTipProxy) }
}

unsafe extern "system" fn loader_focus_qi(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> HRESULT {
    unsafe { LoaderTipProxy::qi_outer(LoaderTipProxy::from_focus_sink(this), riid, ppv) }
}
unsafe extern "system" fn loader_focus_add_ref(this: *mut c_void) -> ULONG {
    unsafe { LoaderTipProxy::add_ref_outer(LoaderTipProxy::from_focus_sink(this)) }
}
unsafe extern "system" fn loader_focus_release(this: *mut c_void) -> ULONG {
    unsafe { LoaderTipProxy::release_outer(LoaderTipProxy::from_focus_sink(this)) }
}

unsafe extern "system" fn loader_tip_activate(
    this: *mut c_void,
    ptim: *mut ITfThreadMgr,
    tid: TfClientId,
) -> HRESULT {
    unsafe { loader_tip_activate_ex(this, ptim, tid, 0) }
}

unsafe extern "system" fn loader_tip_activate_ex(
    this: *mut c_void,
    ptim: *mut ITfThreadMgr,
    tid: TfClientId,
    dw_flags: DWORD,
) -> HRESULT {
    if this.is_null() || ptim.is_null() {
        return E_POINTER;
    }
    let outer = this as *mut LoaderTipProxy;
    let proxy = unsafe { &*outer };

    let (already_active, install_root) = match proxy.state.lock() {
        Ok(mut g) => {
            reap_retired_vec(&mut g.retired);
            (!g.thread_mgr.is_null(), g.backend.install_root())
        }
        Err(_) => return E_FAIL,
    };
    reap_process_retired_modules();
    if already_active {
        unsafe {
            let _ = loader_tip_deactivate(this);
        }
    }

    let mut loaded_slot = String::new();
    let mut loaded_inner: Option<LoadedInnerTip> = None;
    let mut failed_retired: Option<RetiredModule> = None;
    if let Some((slot, dll_path)) = resolve_target_slot(&install_root) {
        let load_res = proxy
            .state
            .lock()
            .map_err(|_| E_FAIL)
            .and_then(|g| g.backend.load_inner_tip(&slot, &dll_path));
        if let Ok(inner) = load_res {
            let hr_inner = unsafe { inner.activate_ex(ptim, tid, dw_flags) };
            if hr_inner >= 0 {
                loaded_slot = slot;
                loaded_inner = Some(inner);
            } else {
                failed_retired = unsafe { inner.deactivate_and_retire() };
            }
        }
    }

    unsafe {
        com_add_ref(ptim as *mut c_void);
    }
    let mut focus_cookie: DWORD = TF_INVALID_COOKIE;
    if let Ok(src_ptr) = unsafe { com_query_interface(ptim as *mut c_void, &IID_ITF_SOURCE) } {
        let src = src_ptr as *mut ITfSource;
        let mut cookie: DWORD = TF_INVALID_COOKIE;
        let hr = unsafe {
            ((*(*src).lp_vtbl).advise_sink)(
                src_ptr,
                &IID_ITF_THREAD_FOCUS_SINK,
                LoaderTipProxy::focus_sink_ptr(outer),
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

    let Ok(mut guard) = proxy.state.lock() else {
        if let Some(busy) = failed_retired {
            park_process_retired(busy);
        }
        if let Some(inner) = loaded_inner
            && let Some(busy) = unsafe { inner.deactivate_and_retire() }
        {
            park_process_retired(busy);
        }
        unsafe {
            com_release(ptim as *mut c_void);
        }
        return E_FAIL;
    };
    if let Some(busy) = failed_retired {
        guard.retired.push(busy);
    }
    guard.thread_mgr = ptim;
    guard.tid = tid;
    guard.activate_flags = dw_flags;
    guard.focus_cookie = focus_cookie;
    guard.loaded_slot = loaded_slot;
    guard.inner = loaded_inner;
    drop(guard);

    S_OK
}

unsafe extern "system" fn loader_tip_deactivate(this: *mut c_void) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    let outer = this as *mut LoaderTipProxy;
    let proxy = unsafe { &*outer };
    let Ok(mut guard) = proxy.state.lock() else {
        return E_FAIL;
    };

    let ptim = std::mem::replace(&mut guard.thread_mgr, ptr::null_mut());
    guard.tid = TF_CLIENTID_NULL;
    guard.activate_flags = 0;
    let cookie = std::mem::replace(&mut guard.focus_cookie, TF_INVALID_COOKIE);
    guard.loaded_slot.clear();
    let old_inner = guard.inner.take();
    reap_retired_vec(&mut guard.retired);
    drop(guard);

    if let Some(inner) = old_inner
        && let Some(busy) = unsafe { inner.deactivate_and_retire() }
    {
        if let Ok(mut g) = proxy.state.lock() {
            g.retired.push(busy);
        } else {
            park_process_retired(busy);
        }
    }
    reap_process_retired_modules();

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
        unsafe {
            com_release(ptim as *mut c_void);
        }
    }
    S_OK
}

unsafe extern "system" fn loader_focus_on_set(this: *mut c_void) -> HRESULT {
    let outer = unsafe { LoaderTipProxy::from_focus_sink(this) };
    let proxy = unsafe { &*outer };

    let (install_root, current_slot, ptim, tid, flags) = match proxy.state.lock() {
        Ok(mut g) => {
            reap_retired_vec(&mut g.retired);
            if g.thread_mgr.is_null() {
                return S_OK;
            }
            unsafe {
                com_add_ref(g.thread_mgr as *mut c_void);
            }
            (
                g.backend.install_root(),
                g.loaded_slot.clone(),
                g.thread_mgr,
                g.tid,
                g.activate_flags,
            )
        }
        Err(_) => return S_OK,
    };
    reap_process_retired_modules();

    let Some((target_slot, dll_path)) = resolve_target_slot(&install_root) else {
        unsafe {
            com_release(ptim as *mut c_void);
        }
        return S_OK;
    };

    if target_slot == current_slot {
        unsafe {
            com_release(ptim as *mut c_void);
        }
        return S_OK;
    }

    let old_inner = match proxy.state.lock() {
        Ok(mut g) => g.inner.take(),
        Err(_) => {
            unsafe {
                com_release(ptim as *mut c_void);
            }
            return S_OK;
        }
    };
    if let Some(old) = old_inner
        && let Some(busy) = unsafe { old.deactivate_and_retire() }
    {
        if let Ok(mut g) = proxy.state.lock() {
            g.retired.push(busy);
        } else {
            park_process_retired(busy);
        }
    }

    let load_res = proxy
        .state
        .lock()
        .map_err(|_| E_FAIL)
        .and_then(|g| g.backend.load_inner_tip(&target_slot, &dll_path));

    if let Ok(new_inner) = load_res {
        let hr = unsafe { new_inner.activate_ex(ptim, tid, flags) };
        if hr >= 0 {
            let mut keep_away = None;
            if let Ok(mut g) = proxy.state.lock() {
                if !g.thread_mgr.is_null() && g.inner.is_none() {
                    g.loaded_slot = target_slot;
                    g.inner = Some(new_inner);
                } else {
                    keep_away = Some(new_inner);
                }
            } else {
                keep_away = Some(new_inner);
            }
            if let Some(orphan) = keep_away
                && let Some(busy) = unsafe { orphan.deactivate_and_retire() }
            {
                if let Ok(mut g) = proxy.state.lock() {
                    g.retired.push(busy);
                } else {
                    park_process_retired(busy);
                }
            }
        } else if let Some(busy) = unsafe { new_inner.deactivate_and_retire() } {
            if let Ok(mut g) = proxy.state.lock() {
                g.retired.push(busy);
            } else {
                park_process_retired(busy);
            }
        }
    }

    unsafe {
        com_release(ptim as *mut c_void);
    }
    S_OK
}

unsafe extern "system" fn loader_focus_on_kill(_this: *mut c_void) -> HRESULT {
    S_OK
}

// ============================================================================
// Windows COM DLL Exports & Registration
// ============================================================================

#[cfg(target_os = "windows")]
mod win_loader {
    use super::*;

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

    const TF_PROFILETYPE_INPUTPROCESSOR: DWORD = 0x0001;
    const TF_RIP_FLAG_FREEUNUSEDLIBRARIES: DWORD = 0x0000_0001;
    const TF_IPPMF_FORSESSION: DWORD = 0x2000_0000;
    const TF_IPPMF_ENABLEPROFILE: DWORD = 0x0000_0001;
    const TF_IPPMF_DISABLEPROFILE: DWORD = 0x0000_0002;

    const CLSID_TF_INPUT_PROCESSOR_PROFILES: Guid = Guid::new(
        0x33C5_3A50,
        0xF456,
        0x4884,
        [0xB0, 0x49, 0x85, 0xFD, 0x64, 0x3E, 0xCF, 0xED],
    );
    const IID_ITF_INPUT_PROCESSOR_PROFILES: Guid = Guid::new(
        0x1F02_B6C5,
        0x7842,
        0x4EE6,
        [0x8A, 0x0B, 0x9A, 0x24, 0x18, 0x3A, 0x95, 0xCA],
    );
    const IID_ITF_INPUT_PROCESSOR_PROFILE_MGR: Guid = Guid::new(
        0x71C6_E74C,
        0x0F28,
        0x11D8,
        [0xA8, 0x2A, 0x00, 0x06, 0x5B, 0x84, 0x43, 0x5C],
    );
    const CLSID_TF_CATEGORY_MGR: Guid = Guid::new(
        0xA4B5_44A1,
        0x438D,
        0x4B41,
        [0x93, 0x25, 0x86, 0x95, 0x23, 0xE2, 0xD6, 0xC7],
    );
    const IID_ITF_CATEGORY_MGR: Guid = Guid::new(
        0xC3AC_EFB5,
        0xF69D,
        0x4905,
        [0x93, 0x8F, 0xFC, 0xAD, 0xCF, 0x4B, 0xE8, 0x30],
    );

    const ALL_CATEGORIES: &[Guid] = &[
        Guid::new(
            0x3474_5C63,
            0xB2F0,
            0x4784,
            [0x8B, 0x67, 0x5E, 0x12, 0xC8, 0x70, 0x1A, 0x31],
        ),
        Guid::new(
            0x49D2_F9CE,
            0x1F5E,
            0x11D7,
            [0xA6, 0xD3, 0x00, 0x06, 0x5B, 0x84, 0x43, 0x5C],
        ),
        Guid::new(
            0x49D2_F9CF,
            0x1F5E,
            0x11D7,
            [0xA6, 0xD3, 0x00, 0x06, 0x5B, 0x84, 0x43, 0x5C],
        ),
        Guid::new(
            0xCCF0_5DD7,
            0x4A87,
            0x11D7,
            [0xA6, 0xE2, 0x00, 0x06, 0x5B, 0x84, 0x43, 0x5C],
        ),
        Guid::new(
            0x3642_15D9,
            0x75BC,
            0x11D7,
            [0xA6, 0xEF, 0x00, 0x06, 0x5B, 0x84, 0x43, 0x5C],
        ),
        Guid::new(
            0x13A0_16DF,
            0x560B,
            0x46CD,
            [0x94, 0x7A, 0x4C, 0x3A, 0xF1, 0xE0, 0xE3, 0x5D],
        ),
        Guid::new(
            0x2550_4FB4,
            0x7BAB,
            0x4BC1,
            [0x9C, 0x69, 0xCF, 0x81, 0x89, 0x0F, 0x0E, 0xF5],
        ),
    ];

    #[repr(C)]
    struct ITfInputProcessorProfilesVtbl {
        base: IUnknownVtbl,
        register: unsafe extern "system" fn(this: *mut c_void, rclsid: *const Guid) -> HRESULT,
        unregister: unsafe extern "system" fn(this: *mut c_void, rclsid: *const Guid) -> HRESULT,
        add_language_profile: unsafe extern "system" fn(
            this: *mut c_void,
            rclsid: *const Guid,
            langid: WORD,
            guid_profile: *const Guid,
            pch_desc: *const u16,
            cch_desc: ULONG,
            pch_icon_file: *const u16,
            cch_file: ULONG,
            u_icon_index: ULONG,
        ) -> HRESULT,
        remove_language_profile: unsafe extern "system" fn(
            this: *mut c_void,
            rclsid: *const Guid,
            langid: WORD,
            guid_profile: *const Guid,
        ) -> HRESULT,
        enum_input_processor_info: *const c_void,
        get_default_language_profile: *const c_void,
        set_default_language_profile: unsafe extern "system" fn(
            this: *mut c_void,
            langid: WORD,
            rclsid: *const Guid,
            guid_profiles: *const Guid,
        ) -> HRESULT,
        activate_language_profile: unsafe extern "system" fn(
            this: *mut c_void,
            rclsid: *const Guid,
            langid: WORD,
            guid_profiles: *const Guid,
        ) -> HRESULT,
        get_active_language_profile: *const c_void,
        _unused_mid: [*const c_void; 5],
        enable_language_profile: unsafe extern "system" fn(
            this: *mut c_void,
            rclsid: *const Guid,
            langid: WORD,
            guid_profile: *const Guid,
            f_enable: BOOL,
        ) -> HRESULT,
        is_enabled_language_profile: *const c_void,
        enable_language_profile_by_default: unsafe extern "system" fn(
            this: *mut c_void,
            rclsid: *const Guid,
            langid: WORD,
            guid_profile: *const Guid,
            f_enable: BOOL,
        ) -> HRESULT,
        substitute_keyboard_layout: *const c_void,
    }

    #[repr(C)]
    struct ITfInputProcessorProfiles {
        lp_vtbl: *const ITfInputProcessorProfilesVtbl,
    }

    #[repr(C)]
    struct ITfInputProcessorProfileMgrVtbl {
        base: IUnknownVtbl,
        activate_profile: unsafe extern "system" fn(
            this: *mut c_void,
            dw_profile_type: DWORD,
            langid: WORD,
            clsid: *const Guid,
            guid_profile: *const Guid,
            hkl: *mut c_void,
            dw_flags: DWORD,
        ) -> HRESULT,
        deactivate_profile: unsafe extern "system" fn(
            this: *mut c_void,
            dw_profile_type: DWORD,
            langid: WORD,
            clsid: *const Guid,
            guid_profile: *const Guid,
            hkl: *mut c_void,
            dw_flags: DWORD,
        ) -> HRESULT,
        _unused_mid: [*const c_void; 2],
        release_input_processor: unsafe extern "system" fn(
            this: *mut c_void,
            rclsid: *const Guid,
            dw_flags: DWORD,
        ) -> HRESULT,
        _unused_tail: [*const c_void; 3],
    }

    #[repr(C)]
    struct ITfInputProcessorProfileMgr {
        lp_vtbl: *const ITfInputProcessorProfileMgrVtbl,
    }

    #[repr(C)]
    struct ITfCategoryMgrVtbl {
        base: IUnknownVtbl,
        register_category: unsafe extern "system" fn(
            this: *mut c_void,
            rclsid: *const Guid,
            rcatid: *const Guid,
            rguid: *const Guid,
        ) -> HRESULT,
        unregister_category: unsafe extern "system" fn(
            this: *mut c_void,
            rclsid: *const Guid,
            rcatid: *const Guid,
            rguid: *const Guid,
        ) -> HRESULT,
    }

    #[repr(C)]
    struct ITfCategoryMgr {
        lp_vtbl: *const ITfCategoryMgrVtbl,
    }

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

    fn resolve_loader_hinstance() -> *mut c_void {
        let cached = LOADER_HINSTANCE.load(Ordering::Acquire);
        if !cached.is_null() {
            return cached;
        }
        let mut hmod: *mut c_void = ptr::null_mut();
        let ok = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                    | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                resolve_loader_hinstance as *const () as *const u16,
                &mut hmod,
            )
        };
        if ok != 0 && !hmod.is_null() {
            LOADER_HINSTANCE.store(hmod, Ordering::Release);
            hmod
        } else {
            ptr::null_mut()
        }
    }

    fn get_loader_dll_path() -> Result<String, HRESULT> {
        let hinst = resolve_loader_hinstance();
        let mut buf = vec![0u16; 1024];
        let len = unsafe { GetModuleFileNameW(hinst, buf.as_mut_ptr(), buf.len() as DWORD) };
        if len == 0 || (len as usize) >= buf.len() {
            return Err(SELFREG_E_CLASS);
        }
        Ok(String::from_utf16_lossy(&buf[..len as usize]))
    }

    unsafe fn win32_can_unload_module(hmod: *mut c_void) -> bool {
        if hmod.is_null() {
            return true;
        }
        type DllCanUnloadNowFn = unsafe extern "system" fn() -> HRESULT;
        let proc_ptr = unsafe { GetProcAddress(hmod, c"DllCanUnloadNow".as_ptr().cast()) };
        if proc_ptr.is_null() {
            return false;
        }
        let can_unload: DllCanUnloadNowFn = unsafe { std::mem::transmute(proc_ptr) };
        unsafe { can_unload() == S_OK }
    }

    unsafe fn free_win32_library(hmod: *mut c_void) {
        if !hmod.is_null() {
            unsafe {
                let _ = FreeLibrary(hmod);
            }
        }
    }

    unsafe fn safe_free_or_retire_win32_module(hmod: *mut c_void) {
        if hmod.is_null() {
            return;
        }
        let retired = RetiredModule {
            module_handle: hmod,
            can_unload_fn: Some(win32_can_unload_module),
            release_module_fn: Some(free_win32_library),
        };
        park_process_retired(retired);
    }

    struct Win32SlotLoaderBackend {
        root: PathBuf,
    }

    impl Win32SlotLoaderBackend {
        fn discover() -> Self {
            let root = get_loader_dll_path()
                .ok()
                .map(PathBuf::from)
                .and_then(|dll_path| {
                    // Check up to 3 ancestor directories so both `tsf\halfcut_tsf_loader.dll`
                    // and `tsf\<arch>\halfcut_tsf_loader.dll` (x86/x64/arm64) resolve `<InstallRoot>`.
                    let mut cur = dll_path.parent()?;
                    for _ in 0..3 {
                        if cur.join("current_slot.txt").exists() || cur.join("tsf").is_dir() {
                            return Some(cur.to_path_buf());
                        }
                        match cur.parent() {
                            Some(next) => cur = next,
                            None => break,
                        }
                    }
                    dll_path
                        .parent()
                        .and_then(Path::parent)
                        .map(Path::to_path_buf)
                })
                .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\halfcut"));
            Self { root }
        }
    }

    impl SlotLoaderBackend for Win32SlotLoaderBackend {
        fn install_root(&self) -> PathBuf {
            self.root.clone()
        }

        fn load_inner_tip(&self, _slot: &str, dll_path: &Path) -> Result<LoadedInnerTip, HRESULT> {
            type DllGetClassObjectFn = unsafe extern "system" fn(
                rclsid: *const Guid,
                riid: *const Guid,
                ppv: *mut *mut c_void,
            ) -> HRESULT;

            let wide = to_wide_null(&dll_path.as_os_str().to_string_lossy());
            let hmod = unsafe { LoadLibraryW(wide.as_ptr()) };
            if hmod.is_null() {
                return Err(CLASS_E_CLASSNOTAVAILABLE);
            }

            let proc_ptr = unsafe { GetProcAddress(hmod, c"DllGetClassObject".as_ptr().cast()) };
            if proc_ptr.is_null() {
                unsafe {
                    safe_free_or_retire_win32_module(hmod);
                }
                return Err(CLASS_E_CLASSNOTAVAILABLE);
            }

            let get_class_obj: DllGetClassObjectFn = unsafe { std::mem::transmute(proc_ptr) };
            let mut cf_raw: *mut c_void = ptr::null_mut();
            let hr_cf =
                unsafe { get_class_obj(&CLSID_HALFCUT_TIP, &IID_ICLASS_FACTORY, &mut cf_raw) };
            if hr_cf < 0 || cf_raw.is_null() {
                unsafe {
                    safe_free_or_retire_win32_module(hmod);
                }
                return Err(if hr_cf < 0 {
                    hr_cf
                } else {
                    CLASS_E_CLASSNOTAVAILABLE
                });
            }

            let cf_vtbl = unsafe { &**(cf_raw as *const *const IClassFactoryVtbl) };
            let mut tip_raw: *mut c_void = ptr::null_mut();
            let hr_inst = unsafe {
                (cf_vtbl.create_instance)(
                    cf_raw,
                    ptr::null_mut(),
                    &IID_ITF_TEXT_INPUT_PROCESSOR_EX,
                    &mut tip_raw,
                )
            };
            unsafe {
                com_release(cf_raw);
            }
            if hr_inst < 0 || tip_raw.is_null() {
                unsafe {
                    safe_free_or_retire_win32_module(hmod);
                }
                return Err(if hr_inst < 0 { hr_inst } else { E_NOINTERFACE });
            }

            Ok(unsafe {
                LoadedInnerTip::new_with_unload_check(
                    tip_raw as *mut ITfTextInputProcessorEx,
                    hmod,
                    Some(win32_can_unload_module),
                    Some(free_win32_library),
                )
            })
        }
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

        for cat_guid in ALL_CATEGORIES {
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

    fn transient_clsids() -> [Guid; 9] {
        [
            tip_clsid_for_semver(0, 1, 7),
            tip_clsid_for_semver(0, 1, 8),
            tip_clsid_for_semver(0, 1, 9),
            tip_clsid_for_semver(0, 1, 10),
            tip_clsid_for_semver(0, 1, 11),
            tip_clsid_for_semver(0, 1, 12),
            tip_clsid_for_semver(0, 1, 13),
            tip_clsid_for_semver(0, 1, 14),
            tip_clsid_for_semver(0, 1, 15),
        ]
    }

    fn purge_clsid(
        cat_ptr: *mut c_void,
        prof_ptr: *mut c_void,
        mgr_ptr: *mut c_void,
        target_clsid: &Guid,
        uninstall_user_tip: bool,
    ) {
        if uninstall_user_tip {
            invoke_input_dll_fn(c"InstallLayoutOrTip", target_clsid, ILOT_UNINSTALL);
        }
        if !cat_ptr.is_null() {
            let cat_mgr = cat_ptr as *mut ITfCategoryMgr;
            for cat_guid in ALL_CATEGORIES {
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

    fn activate_session_wide(prof_ptr: *mut c_void) {
        if prof_ptr.is_null() {
            return;
        }
        invoke_input_dll_fn(c"SetDefaultLayoutOrTip", &CLSID_HALFCUT_TIP, 0);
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

    fn with_msctf_managers<F: FnOnce(*mut c_void, *mut c_void, *mut c_void)>(f: F) {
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

        f(cat_ptr, prof_ptr, mgr_ptr);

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

    static LOADER_CLASS_FACTORY_VTBL: IClassFactoryVtbl = IClassFactoryVtbl {
        base: IUnknownVtbl {
            query_interface: lcf_qi,
            add_ref: lcf_add_ref,
            release: lcf_release,
        },
        create_instance: lcf_create_instance,
        lock_server: lcf_lock_server,
    };

    #[repr(C)]
    struct LoaderClassFactory {
        lp_vtbl: *const IClassFactoryVtbl,
        ref_count: AtomicU32,
    }

    impl LoaderClassFactory {
        fn new_boxed() -> *mut Self {
            LOADER_DLL_REF_COUNT.fetch_add(1, Ordering::Relaxed);
            Box::into_raw(Box::new(Self {
                lp_vtbl: &LOADER_CLASS_FACTORY_VTBL,
                ref_count: AtomicU32::new(1),
            }))
        }
    }

    unsafe extern "system" fn lcf_qi(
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
        if iid == IID_IUNKNOWN || iid == IID_ICLASS_FACTORY {
            unsafe {
                *ppv = this;
                lcf_add_ref(this);
            }
            S_OK
        } else {
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn lcf_add_ref(this: *mut c_void) -> ULONG {
        let cf = unsafe { &*(this as *const LoaderClassFactory) };
        cf.ref_count.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn lcf_release(this: *mut c_void) -> ULONG {
        let cf = unsafe { &*(this as *const LoaderClassFactory) };
        let prev = cf.ref_count.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            unsafe {
                drop(Box::from_raw(this as *mut LoaderClassFactory));
            }
            LOADER_DLL_REF_COUNT.fetch_sub(1, Ordering::Release);
        }
        prev.saturating_sub(1)
    }

    unsafe extern "system" fn lcf_create_instance(
        _this: *mut c_void,
        p_unk_outer: *mut c_void,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if ppv.is_null() {
            return E_POINTER;
        }
        unsafe {
            *ppv = ptr::null_mut();
        }
        if !p_unk_outer.is_null() {
            return CLASS_E_NOAGGREGATION;
        }
        if riid.is_null() {
            return E_POINTER;
        }
        let proxy =
            LoaderTipProxy::new_boxed_with_backend(Box::new(Win32SlotLoaderBackend::discover()));
        let hr = unsafe { LoaderTipProxy::qi_outer(proxy, riid, ppv) };
        unsafe {
            LoaderTipProxy::release_outer(proxy);
        }
        hr
    }

    unsafe extern "system" fn lcf_lock_server(_this: *mut c_void, f_lock: BOOL) -> HRESULT {
        if f_lock != 0 {
            LOADER_DLL_REF_COUNT.fetch_add(1, Ordering::Relaxed);
        } else {
            LOADER_DLL_REF_COUNT.fetch_sub(1, Ordering::Release);
        }
        S_OK
    }

    /// Windows DLL load entry point recording `halfcut_tsf_loader.dll`'s module handle.
    ///
    /// # Safety
    /// Invoked by the Windows loader with a valid `HINSTANCE`.
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn DllMain(
        hinst_dll: *mut c_void,
        fdw_reason: DWORD,
        _lpv_reserved: *mut c_void,
    ) -> BOOL {
        if fdw_reason == DLL_PROCESS_ATTACH {
            LOADER_HINSTANCE.store(hinst_dll, Ordering::Release);
            unsafe {
                let _ = DisableThreadLibraryCalls(hinst_dll);
            }
        }
        1
    }

    /// Windows COM class factory entry point exported by `halfcut_tsf_loader.dll`.
    ///
    /// # Safety
    /// If non-null, `rclsid`, `riid`, and `ppv` must point to valid readable/writable COM memory.
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn DllGetClassObject(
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
        if unsafe { *rclsid } != CLSID_HALFCUT_TIP {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let cf = LoaderClassFactory::new_boxed() as *mut c_void;
        let hr = unsafe { lcf_qi(cf, riid, ppv) };
        unsafe {
            lcf_release(cf);
        }
        hr
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn DllCanUnloadNow() -> HRESULT {
        reap_process_retired_modules();
        if active_loader_ref_count() == 0 {
            S_OK
        } else {
            S_FALSE
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn DllRegisterServer() -> HRESULT {
        let Ok(dll_path) = get_loader_dll_path() else {
            return SELFREG_E_CLASS;
        };
        let reg_res = match write_registry_tree(HKEY_LOCAL_MACHINE, &dll_path) {
            Ok(()) => Ok(()),
            Err(ERROR_ACCESS_DENIED) => write_registry_tree(HKEY_CURRENT_USER, &dll_path),
            Err(e) => Err(e),
        };
        if reg_res.is_err() {
            return SELFREG_E_CLASS;
        }
        with_msctf_managers(|cat_ptr, prof_ptr, mgr_ptr| {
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
                for cat_guid in ALL_CATEGORIES {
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
            for old_clsid in transient_clsids() {
                if old_clsid != CLSID_HALFCUT_TIP && clsid_present_in_registry(&old_clsid) {
                    purge_clsid(cat_ptr, prof_ptr, mgr_ptr, &old_clsid, false);
                }
            }
            activate_session_wide(prof_ptr);
        });
        S_OK
    }

    /// Invoked via `regsvr32.exe /s /n /i:refresh halfcut_tsf_loader.dll` in the non-elevated
    /// interactive user desktop session after an update.
    ///
    /// # Safety
    /// If non-null, `psz_cmd_line` must point to a NUL-terminated UTF-16 command string.
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn DllInstall(b_install: BOOL, psz_cmd_line: *const u16) -> HRESULT {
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
            with_msctf_managers(|cat_ptr, prof_ptr, mgr_ptr| {
                invoke_input_dll_fn(c"InstallLayoutOrTip", &CLSID_HALFCUT_TIP, 0);
                for old_clsid in transient_clsids() {
                    if old_clsid != CLSID_HALFCUT_TIP && clsid_present_in_registry(&old_clsid) {
                        purge_clsid(cat_ptr, prof_ptr, mgr_ptr, &old_clsid, true);
                    }
                }
                activate_session_wide(prof_ptr);
            });
            return S_OK;
        }
        if b_install != 0 {
            DllRegisterServer()
        } else {
            DllUnregisterServer()
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn DllUnregisterServer() -> HRESULT {
        with_msctf_managers(|cat_ptr, prof_ptr, mgr_ptr| {
            purge_clsid(cat_ptr, prof_ptr, mgr_ptr, &CLSID_HALFCUT_TIP, true);
            for old_clsid in transient_clsids() {
                if old_clsid != CLSID_HALFCUT_TIP && clsid_present_in_registry(&old_clsid) {
                    purge_clsid(cat_ptr, prof_ptr, mgr_ptr, &old_clsid, true);
                }
            }
        });
        S_OK
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[derive(Default)]
    struct HotSwapLog {
        events: Vec<String>,
        advised_focus_sink: Option<*mut c_void>,
    }

    unsafe impl Send for HotSwapLog {}

    #[repr(C)]
    struct MockInnerTip {
        vtbl: *const ITfTextInputProcessorExVtbl,
        ref_count: AtomicU32,
        slot: String,
        log: Arc<Mutex<HotSwapLog>>,
    }

    static MOCK_INNER_VTBL: ITfTextInputProcessorExVtbl = ITfTextInputProcessorExVtbl {
        base: ITfTextInputProcessorVtbl {
            base: IUnknownVtbl {
                query_interface: mock_inner_qi,
                add_ref: mock_inner_add_ref,
                release: mock_inner_release,
            },
            activate: mock_inner_activate,
            deactivate: mock_inner_deactivate,
        },
        activate_ex: mock_inner_activate_ex,
    };

    unsafe extern "system" fn mock_inner_qi(
        this: *mut c_void,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        let iid = unsafe { *riid };
        if iid == IID_IUNKNOWN
            || iid == IID_ITF_TEXT_INPUT_PROCESSOR
            || iid == IID_ITF_TEXT_INPUT_PROCESSOR_EX
        {
            unsafe {
                *ppv = this;
                mock_inner_add_ref(this);
            }
            S_OK
        } else {
            unsafe {
                *ppv = ptr::null_mut();
            }
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn mock_inner_add_ref(this: *mut c_void) -> ULONG {
        let inner = unsafe { &*(this as *const MockInnerTip) };
        inner.ref_count.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn mock_inner_release(this: *mut c_void) -> ULONG {
        let inner = unsafe { &*(this as *const MockInnerTip) };
        let prev = inner.ref_count.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            inner
                .log
                .lock()
                .unwrap()
                .events
                .push(format!("release:{}", inner.slot));
            unsafe {
                drop(Box::from_raw(this as *mut MockInnerTip));
            }
        }
        prev.saturating_sub(1)
    }

    unsafe extern "system" fn mock_inner_activate(
        this: *mut c_void,
        ptim: *mut ITfThreadMgr,
        tid: TfClientId,
    ) -> HRESULT {
        unsafe { mock_inner_activate_ex(this, ptim, tid, 0) }
    }

    unsafe extern "system" fn mock_inner_activate_ex(
        this: *mut c_void,
        _ptim: *mut ITfThreadMgr,
        tid: TfClientId,
        flags: DWORD,
    ) -> HRESULT {
        let inner = unsafe { &*(this as *const MockInnerTip) };
        inner
            .log
            .lock()
            .unwrap()
            .events
            .push(format!("activate:{}:tid={tid}:flags={flags}", inner.slot));
        S_OK
    }

    unsafe extern "system" fn mock_inner_deactivate(this: *mut c_void) -> HRESULT {
        let inner = unsafe { &*(this as *const MockInnerTip) };
        inner
            .log
            .lock()
            .unwrap()
            .events
            .push(format!("deactivate:{}", inner.slot));
        S_OK
    }

    struct MockLoaderBackend {
        root: PathBuf,
        log: Arc<Mutex<HotSwapLog>>,
    }

    unsafe fn mock_free_module(hmod: *mut c_void) {
        let _ = hmod;
    }

    impl SlotLoaderBackend for MockLoaderBackend {
        fn install_root(&self) -> PathBuf {
            self.root.clone()
        }

        fn load_inner_tip(&self, slot: &str, _dll_path: &Path) -> Result<LoadedInnerTip, HRESULT> {
            self.log.lock().unwrap().events.push(format!("load:{slot}"));
            let boxed = Box::into_raw(Box::new(MockInnerTip {
                vtbl: &MOCK_INNER_VTBL,
                ref_count: AtomicU32::new(1),
                slot: slot.to_owned(),
                log: Arc::clone(&self.log),
            }));
            Ok(unsafe {
                LoadedInnerTip::new(
                    boxed as *mut ITfTextInputProcessorEx,
                    ptr::dangling_mut::<c_void>(),
                    Some(mock_free_module),
                )
            })
        }
    }

    #[repr(C)]
    struct MockTm {
        vtbl: *const ITfThreadMgrVtbl,
        src_vtbl: *const ITfSourceVtbl,
        log: Arc<Mutex<HotSwapLog>>,
    }

    unsafe extern "system" fn noop_add_ref(_this: *mut c_void) -> ULONG {
        2
    }
    unsafe extern "system" fn noop_release(_this: *mut c_void) -> ULONG {
        1
    }

    unsafe extern "system" fn mock_tm_qi(
        this: *mut c_void,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        let tm = this as *mut MockTm;
        let iid = unsafe { *riid };
        unsafe {
            if iid == IID_IUNKNOWN || iid == IID_ITF_THREAD_MGR {
                *ppv = tm as *mut c_void;
                S_OK
            } else if iid == IID_ITF_SOURCE {
                *ppv = (&raw mut (*tm).src_vtbl) as *mut c_void;
                S_OK
            } else {
                *ppv = ptr::null_mut();
                E_NOINTERFACE
            }
        }
    }

    unsafe extern "system" fn mock_src_advise(
        this: *mut c_void,
        riid: *const Guid,
        punk: *mut c_void,
        pdw_cookie: *mut DWORD,
    ) -> HRESULT {
        let tm = unsafe { (this as *mut u8).sub(offset_of!(MockTm, src_vtbl)) as *mut MockTm };
        if unsafe { *riid } == IID_ITF_THREAD_FOCUS_SINK {
            unsafe {
                (*tm).log.lock().unwrap().advised_focus_sink = Some(punk);
                *pdw_cookie = 901;
            }
            S_OK
        } else {
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn mock_src_unadvise(_this: *mut c_void, _cookie: DWORD) -> HRESULT {
        S_OK
    }

    static MOCK_TM_VTBL: ITfThreadMgrVtbl = ITfThreadMgrVtbl {
        base: IUnknownVtbl {
            query_interface: mock_tm_qi,
            add_ref: noop_add_ref,
            release: noop_release,
        },
        _methods: [ptr::null(); 11],
    };

    static MOCK_SRC_VTBL: ITfSourceVtbl = ITfSourceVtbl {
        base: IUnknownVtbl {
            query_interface: mock_tm_qi,
            add_ref: noop_add_ref,
            release: noop_release,
        },
        advise_sink: mock_src_advise,
        unadvise_sink: mock_src_unadvise,
    };

    static LOADER_TEST_MUTEX: Mutex<()> = Mutex::new(());

    #[test]
    fn loader_proxy_activates_initial_slot_and_live_hot_swaps_on_thread_focus() {
        let _guard = LOADER_TEST_MUTEX.lock().unwrap();
        let temp_root = std::env::temp_dir().join(format!(
            "halfcut_loader_test_{}_{}",
            std::process::id(),
            991
        ));
        let _ = std::fs::remove_dir_all(&temp_root);
        let slot_a_dir = temp_root.join("tsf").join("0.1.10-aaaa1111");
        let slot_b_dir = temp_root.join("tsf").join("0.1.11-bbbb2222");
        std::fs::create_dir_all(&slot_a_dir).unwrap();
        std::fs::create_dir_all(&slot_b_dir).unwrap();
        std::fs::write(slot_a_dir.join(HALFCUT_DLL_NAME), b"stub_a").unwrap();
        std::fs::write(slot_b_dir.join(HALFCUT_DLL_NAME), b"stub_b").unwrap();
        std::fs::write(temp_root.join("current_slot.txt"), "0.1.10-aaaa1111\n").unwrap();

        let log = Arc::new(Mutex::new(HotSwapLog::default()));
        let mut tm = MockTm {
            vtbl: &MOCK_TM_VTBL,
            src_vtbl: &MOCK_SRC_VTBL,
            log: Arc::clone(&log),
        };

        let base_refs = active_loader_ref_count();
        let proxy = LoaderTipProxy::new_boxed_with_backend(Box::new(MockLoaderBackend {
            root: temp_root.clone(),
            log: Arc::clone(&log),
        }));
        let tip_vtbl = unsafe { &**(proxy as *const *const ITfTextInputProcessorExVtbl) };

        assert_eq!(
            unsafe {
                (tip_vtbl.activate_ex)(
                    proxy as *mut c_void,
                    (&raw mut tm) as *mut ITfThreadMgr,
                    42,
                    7,
                )
            },
            S_OK
        );
        assert_eq!(
            unsafe { (*proxy).loaded_slot_name() }.as_deref(),
            Some("0.1.10-aaaa1111")
        );

        let focus_sink = log
            .lock()
            .unwrap()
            .advised_focus_sink
            .expect("focus sink advised");
        let fs_vtbl = unsafe { &**(focus_sink as *const *const ITfThreadFocusSinkVtbl) };
        assert_eq!(unsafe { (fs_vtbl.on_set_thread_focus)(focus_sink) }, S_OK);
        assert_eq!(
            log.lock().unwrap().events,
            vec![
                "load:0.1.10-aaaa1111",
                "activate:0.1.10-aaaa1111:tid=42:flags=7"
            ]
        );

        std::fs::write(temp_root.join("current_slot.txt"), "0.1.11-bbbb2222\n").unwrap();
        assert_eq!(unsafe { (fs_vtbl.on_set_thread_focus)(focus_sink) }, S_OK);
        assert_eq!(
            unsafe { (*proxy).loaded_slot_name() }.as_deref(),
            Some("0.1.11-bbbb2222")
        );
        assert_eq!(
            log.lock().unwrap().events,
            vec![
                "load:0.1.10-aaaa1111",
                "activate:0.1.10-aaaa1111:tid=42:flags=7",
                "deactivate:0.1.10-aaaa1111",
                "release:0.1.10-aaaa1111",
                "load:0.1.11-bbbb2222",
                "activate:0.1.11-bbbb2222:tid=42:flags=7",
            ]
        );

        assert_eq!(
            unsafe { (tip_vtbl.base.deactivate)(proxy as *mut c_void) },
            S_OK
        );
        unsafe {
            LoaderTipProxy::release_outer(proxy);
        }
        assert_eq!(active_loader_ref_count(), base_refs);
        assert_eq!(
            log.lock().unwrap().events.last().map(String::as_str),
            Some("release:0.1.11-bbbb2222")
        );

        let _ = std::fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn resolve_target_slot_supports_multi_arch_with_flat_fallback() {
        let temp_root = std::env::temp_dir().join(format!(
            "halfcut_loader_arch_test_{}_{}",
            std::process::id(),
            42
        ));
        let _ = std::fs::remove_dir_all(&temp_root);
        let slot_dir = temp_root.join("tsf").join("0.1.20-arch");
        let x64_dir = slot_dir.join("x64");
        let x86_dir = slot_dir.join("x86");
        let arm64_dir = slot_dir.join("arm64");
        std::fs::create_dir_all(&x64_dir).unwrap();
        std::fs::create_dir_all(&x86_dir).unwrap();
        std::fs::create_dir_all(&arm64_dir).unwrap();
        std::fs::write(slot_dir.join(HALFCUT_DLL_NAME), b"flat").unwrap();
        std::fs::write(x64_dir.join(HALFCUT_DLL_NAME), b"x64").unwrap();
        std::fs::write(x86_dir.join(HALFCUT_DLL_NAME), b"x86").unwrap();
        std::fs::write(arm64_dir.join(HALFCUT_DLL_NAME), b"arm64").unwrap();
        std::fs::write(temp_root.join("current_slot.txt"), "0.1.20-arch\n").unwrap();

        let (s, p) = resolve_target_slot_for_arch(&temp_root, "x64").unwrap();
        assert_eq!(s, "0.1.20-arch");
        assert_eq!(p, x64_dir.join(HALFCUT_DLL_NAME));

        let (_, p) = resolve_target_slot_for_arch(&temp_root, "x86").unwrap();
        assert_eq!(p, x86_dir.join(HALFCUT_DLL_NAME));

        let (_, p) = resolve_target_slot_for_arch(&temp_root, "arm64").unwrap();
        assert_eq!(p, arm64_dir.join(HALFCUT_DLL_NAME));

        // Remove arm64 subdir DLL -> falls back to flat tsf/<slot>/halfcut_win_tsf.dll
        std::fs::remove_file(arm64_dir.join(HALFCUT_DLL_NAME)).unwrap();
        let (_, p) = resolve_target_slot_for_arch(&temp_root, "arm64").unwrap();
        assert_eq!(p, slot_dir.join(HALFCUT_DLL_NAME));

        let _ = std::fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn loader_defers_free_library_until_dll_can_unload_now_returns_s_ok() {
        let _guard = LOADER_TEST_MUTEX.lock().unwrap();
        use std::sync::atomic::AtomicBool;

        struct FakeModule {
            can_unload: AtomicBool,
            freed_count: AtomicU32,
        }

        unsafe fn check_unload(hmod: *mut c_void) -> bool {
            let m = unsafe { &*(hmod as *const FakeModule) };
            m.can_unload.load(Ordering::Acquire)
        }

        unsafe fn free_mod(hmod: *mut c_void) {
            let m = unsafe { &*(hmod as *const FakeModule) };
            m.freed_count.fetch_add(1, Ordering::AcqRel);
        }

        struct GatedBackend {
            root: PathBuf,
            mod_a: *const FakeModule,
            mod_b: *const FakeModule,
            log: Arc<Mutex<HotSwapLog>>,
        }
        unsafe impl Send for GatedBackend {}
        unsafe impl Sync for GatedBackend {}

        impl SlotLoaderBackend for GatedBackend {
            fn install_root(&self) -> PathBuf {
                self.root.clone()
            }
            fn load_inner_tip(
                &self,
                slot: &str,
                _dll_path: &Path,
            ) -> Result<LoadedInnerTip, HRESULT> {
                let hmod = if slot.contains("aaaa") {
                    self.mod_a as *mut c_void
                } else {
                    self.mod_b as *mut c_void
                };
                let boxed = Box::into_raw(Box::new(MockInnerTip {
                    vtbl: &MOCK_INNER_VTBL,
                    ref_count: AtomicU32::new(1),
                    slot: slot.to_owned(),
                    log: Arc::clone(&self.log),
                }));
                Ok(unsafe {
                    LoadedInnerTip::new_with_unload_check(
                        boxed as *mut ITfTextInputProcessorEx,
                        hmod,
                        Some(check_unload),
                        Some(free_mod),
                    )
                })
            }
        }

        let temp_root = std::env::temp_dir().join(format!(
            "halfcut_loader_retire_test_{}_{}",
            std::process::id(),
            777
        ));
        let _ = std::fs::remove_dir_all(&temp_root);
        let slot_a_dir = temp_root.join("tsf").join("0.1.10-aaaa");
        let slot_b_dir = temp_root.join("tsf").join("0.1.20-bbbb");
        std::fs::create_dir_all(&slot_a_dir).unwrap();
        std::fs::create_dir_all(&slot_b_dir).unwrap();
        std::fs::write(slot_a_dir.join(HALFCUT_DLL_NAME), b"a").unwrap();
        std::fs::write(slot_b_dir.join(HALFCUT_DLL_NAME), b"b").unwrap();
        std::fs::write(temp_root.join("current_slot.txt"), "0.1.10-aaaa\n").unwrap();

        let mod_a = Box::new(FakeModule {
            can_unload: AtomicBool::new(false),
            freed_count: AtomicU32::new(0),
        });
        let mod_b = Box::new(FakeModule {
            can_unload: AtomicBool::new(true),
            freed_count: AtomicU32::new(0),
        });
        let mod_a_ptr: *const FakeModule = &*mod_a;
        let mod_b_ptr: *const FakeModule = &*mod_b;

        let log = Arc::new(Mutex::new(HotSwapLog::default()));
        let mut tm = MockTm {
            vtbl: &MOCK_TM_VTBL,
            src_vtbl: &MOCK_SRC_VTBL,
            log: Arc::clone(&log),
        };
        let proxy = LoaderTipProxy::new_boxed_with_backend(Box::new(GatedBackend {
            root: temp_root.clone(),
            mod_a: mod_a_ptr,
            mod_b: mod_b_ptr,
            log: Arc::clone(&log),
        }));
        let tip_vtbl = unsafe { &**(proxy as *const *const ITfTextInputProcessorExVtbl) };
        assert_eq!(
            unsafe {
                (tip_vtbl.activate_ex)(proxy as *mut c_void, (&raw mut tm) as *mut ITfThreadMgr, 1, 0)
            },
            S_OK
        );

        // Hot-swap to slot B while slot A still has live COM references (DllCanUnloadNow == S_FALSE)
        std::fs::write(temp_root.join("current_slot.txt"), "0.1.20-bbbb\n").unwrap();
        let focus_sink = log.lock().unwrap().advised_focus_sink.unwrap();
        let fs_vtbl = unsafe { &**(focus_sink as *const *const ITfThreadFocusSinkVtbl) };
        assert_eq!(unsafe { (fs_vtbl.on_set_thread_focus)(focus_sink) }, S_OK);
        assert_eq!(mod_a.freed_count.load(Ordering::Acquire), 0);
        assert_eq!(unsafe { (*proxy).retired_module_count() }, 1);

        // Another focus event while slot A is still busy -> still not freed
        assert_eq!(unsafe { (fs_vtbl.on_set_thread_focus)(focus_sink) }, S_OK);
        assert_eq!(mod_a.freed_count.load(Ordering::Acquire), 0);
        assert_eq!(unsafe { (*proxy).retired_module_count() }, 1);

        // Now slot A finishes all COM refs -> next check frees it safely!
        mod_a.can_unload.store(true, Ordering::Release);
        assert_eq!(unsafe { (fs_vtbl.on_set_thread_focus)(focus_sink) }, S_OK);
        assert_eq!(mod_a.freed_count.load(Ordering::Acquire), 1);
        assert_eq!(unsafe { (*proxy).retired_module_count() }, 0);

        unsafe {
            let _ = (tip_vtbl.base.deactivate)(proxy as *mut c_void);
            LoaderTipProxy::release_outer(proxy);
        }
        assert_eq!(mod_b.freed_count.load(Ordering::Acquire), 1);
        let _ = std::fs::remove_dir_all(&temp_root);
    }
}
