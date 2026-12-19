//! Minimal zero-dependency Windows COM / TSF entrypoints and registry FFI.
//!
//! On Windows targets this module exports:
//! - `DllGetClassObject`
//! - `DllCanUnloadNow`
//! - `DllRegisterServer`
//! - `DllUnregisterServer`
//!
//! On non-Windows targets it compiles cleanly as a lightweight stub so the
//! platform-independent TSF controller and registration helpers remain testable
//! on Linux/macOS without external crates.

#[cfg(target_os = "windows")]
mod win {
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::atomic::{AtomicU32, Ordering};

    use crate::registry::{
        CLSID_HALFCUT_TIP, GUID_HALFCUT_PROFILE, GUID_TFCAT_TIP_KEYBOARD, Guid,
        HALFCUT_DLL_NAME, HALFCUT_LANGID_JA_JP, HALFCUT_TIP_NAME,
    };

    #[allow(non_camel_case_types)]
    pub type HRESULT = i32;
    #[allow(non_camel_case_types)]
    pub type BOOL = i32;
    #[allow(non_camel_case_types)]
    pub type ULONG = u32;
    #[allow(non_camel_case_types)]
    pub type DWORD = u32;
    #[allow(non_camel_case_types)]
    pub type HKEY = *mut c_void;

    pub const S_OK: HRESULT = 0;
    pub const S_FALSE: HRESULT = 1;
    pub const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
    pub const E_POINTER: HRESULT = 0x8000_4003_u32 as i32;
    pub const E_FAIL: HRESULT = 0x8000_4005_u32 as i32;
    pub const CLASS_E_NOAGGREGATION: HRESULT = 0x8004_0110_u32 as i32;
    pub const CLASS_E_CLASSNOTAVAILABLE: HRESULT = 0x8004_0111_u32 as i32;
    pub const SELFREG_E_CLASS: HRESULT = 0x8004_0201_u32 as i32;

    const HKEY_CURRENT_USER: HKEY = 0x8000_0001_usize as HKEY;
    const KEY_WRITE: DWORD = 0x0002_0006;
    const REG_OPTION_NON_VOLATILE: DWORD = 0;
    const REG_SZ: DWORD = 1;
    const REG_DWORD: DWORD = 4;
    const ERROR_SUCCESS: i32 = 0;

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

    #[link(name = "advapi32")]
    unsafe extern "system" {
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

    static DLL_REF_COUNT: AtomicU32 = AtomicU32::new(0);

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
        _riid: *const Guid,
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
        // Full ITfTextInputProcessor COM object instantiation connects to TsfTipController.
        CLASS_E_CLASSNOTAVAILABLE
    }

    unsafe extern "system" fn cf_lock_server(_this: *mut c_void, f_lock: BOOL) -> HRESULT {
        if f_lock != 0 {
            DLL_REF_COUNT.fetch_add(1, Ordering::Relaxed);
        } else {
            DLL_REF_COUNT.fetch_sub(1, Ordering::Release);
        }
        S_OK
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn reg_set_sz(subkey: &str, name: Option<&str>, value: &str) -> Result<(), HRESULT> {
        let subkey_w = to_wide_null(subkey);
        let value_w = to_wide_null(value);
        let name_w = name.map(to_wide_null);
        let name_ptr = name_w.as_ref().map_or(ptr::null(), |v| v.as_ptr());

        let mut hkey: HKEY = ptr::null_mut();
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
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
            return Err(E_FAIL);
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
            Err(E_FAIL)
        }
    }

    fn reg_set_dword(subkey: &str, name: &str, value: u32) -> Result<(), HRESULT> {
        let subkey_w = to_wide_null(subkey);
        let name_w = to_wide_null(name);
        let mut hkey: HKEY = ptr::null_mut();
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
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
            return Err(E_FAIL);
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
            Err(E_FAIL)
        }
    }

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

    #[unsafe(no_mangle)]
    pub extern "system" fn DllCanUnloadNow() -> HRESULT {
        if DLL_REF_COUNT.load(Ordering::Acquire) == 0 {
            S_OK
        } else {
            S_FALSE
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn DllRegisterServer() -> HRESULT {
        let clsid = CLSID_HALFCUT_TIP.to_windows_guid_string();
        let profile = GUID_HALFCUT_PROFILE.to_windows_guid_string();
        let cat = GUID_TFCAT_TIP_KEYBOARD.to_windows_guid_string();
        let langid = format!("0x{HALFCUT_LANGID_JA_JP:08X}");

        let clsid_key = format!("Software\\Classes\\CLSID\\{clsid}");
        let inproc_key = format!("{clsid_key}\\InprocServer32");
        let tip_key = format!(
            "Software\\Microsoft\\CTF\\TIP\\{clsid}\\LanguageProfile\\{langid}\\{profile}"
        );
        let cat_item_key = format!("Software\\Microsoft\\CTF\\TIP\\{clsid}\\Category\\Item\\{clsid}\\{cat}");
        let cat_rev_key =
            format!("Software\\Microsoft\\CTF\\TIP\\{clsid}\\Category\\Category\\{cat}\\{clsid}");

        let res = reg_set_sz(&clsid_key, None, HALFCUT_TIP_NAME)
            .and_then(|()| reg_set_sz(&inproc_key, None, HALFCUT_DLL_NAME))
            .and_then(|()| reg_set_sz(&inproc_key, Some("ThreadingModel"), "Apartment"))
            .and_then(|()| reg_set_sz(&tip_key, Some("Description"), HALFCUT_TIP_NAME))
            .and_then(|()| reg_set_sz(&tip_key, Some("IconFile"), HALFCUT_DLL_NAME))
            .and_then(|()| reg_set_dword(&tip_key, "IconIndex", 0))
            .and_then(|()| reg_set_dword(&tip_key, "Enable", 1))
            .and_then(|()| reg_set_sz(&cat_item_key, None, ""))
            .and_then(|()| reg_set_sz(&cat_rev_key, None, ""));

        match res {
            Ok(()) => S_OK,
            Err(_) => SELFREG_E_CLASS,
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn DllUnregisterServer() -> HRESULT {
        let clsid = CLSID_HALFCUT_TIP.to_windows_guid_string();
        let tip_key = to_wide_null(&format!("Software\\Microsoft\\CTF\\TIP\\{clsid}"));
        let clsid_key = to_wide_null(&format!("Software\\Classes\\CLSID\\{clsid}"));
        unsafe {
            RegDeleteTreeW(HKEY_CURRENT_USER, tip_key.as_ptr());
            RegDeleteTreeW(HKEY_CURRENT_USER, clsid_key.as_ptr());
        }
        S_OK
    }
}

#[cfg(target_os = "windows")]
pub use win::*;
