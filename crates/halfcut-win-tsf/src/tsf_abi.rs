//! Zero-dependency `#[repr(C)]` COM and Microsoft TSF (`msctf.h` / `unknwn.h`) ABI definitions.
//!
//! Compiled unconditionally on all platforms (`extern "system"` uses Win64 ABI on Windows
//! and C ABI on Unix) so the full TSF COM object graph can be exercised directly in Linux
//! unit tests as well as compiled into `halfcut_win_tsf.dll` on Windows.

#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals)]

use std::ffi::c_void;

use crate::registry::Guid;

pub type HRESULT = i32;
pub type BOOL = i32;
pub type ULONG = u32;
pub type DWORD = u32;
pub type WORD = u16;
pub type WPARAM = usize;
pub type LPARAM = isize;
pub type TfClientId = u32;
pub type TfEditCookie = u32;
pub type TfGuidAtom = u32;
pub type VARTYPE = u16;

pub const S_OK: HRESULT = 0;
pub const S_FALSE: HRESULT = 1;
pub const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
pub const E_POINTER: HRESULT = 0x8000_4003_u32 as i32;
pub const E_FAIL: HRESULT = 0x8000_4005_u32 as i32;
pub const E_INVALIDARG: HRESULT = 0x8007_0057_u32 as i32;
pub const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;
pub const CLASS_E_NOAGGREGATION: HRESULT = 0x8004_0110_u32 as i32;
pub const CLASS_E_CLASSNOTAVAILABLE: HRESULT = 0x8004_0111_u32 as i32;
pub const SELFREG_E_CLASS: HRESULT = 0x8004_0201_u32 as i32;

pub const TF_CLIENTID_NULL: TfClientId = 0;
pub const TF_INVALID_COOKIE: DWORD = 0xFFFF_FFFF;
pub const TF_INVALID_GUIDATOM: TfGuidAtom = 0;
pub const TF_INVALID_UIELEMENTID: DWORD = 0xFFFF_FFFF;

// ITfTextInputProcessorEx::ActivateEx flags (`msctf.h`)
pub const TF_TMAE_UIELEMENTENABLEDONLY: DWORD = 0x0000_0004;

// TF_DEFAULT_SELECTION (`msctf.h`)
pub const TF_DEFAULT_SELECTION: u32 = 0xFFFF_FFFF;

// TS_STATUS flags (`textstor.h`)
pub const TS_SD_READONLY: DWORD = 0x0000_0001;

// VARIANT types (`wtypes.h`)
pub const VT_EMPTY: VARTYPE = 0;
pub const VT_I4: VARTYPE = 3;
pub const VT_UNKNOWN: VARTYPE = 13;

// Compartment conversion mode flags (`msctf.h`)
pub const TF_CONVERSIONMODE_ALPHANUMERIC: i32 = 0x0000;
pub const TF_CONVERSIONMODE_NATIVE: i32 = 0x0001;
pub const TF_CONVERSIONMODE_KATAKANA: i32 = 0x0002;
pub const TF_CONVERSIONMODE_FULLSHAPE: i32 = 0x0008;
pub const TF_CONVERSIONMODE_ROMAN: i32 = 0x0010;

// InputScope enum values (`inputscope.h`)
pub const IS_PASSWORD: u32 = 31;
pub const IS_NUMERIC_PIN: u32 = 32;
pub const IS_ALPHANUMERIC_PIN: u32 = 33;
pub const IS_PRIVATE: u32 = 58;

// Display attribute constants (`msctf.h`)
pub const TF_CT_NONE: u32 = 0;
pub const TF_LS_NONE: u32 = 0;
pub const TF_LS_SOLID: u32 = 1;
pub const TF_LS_DOT: u32 = 2;
pub const TF_LS_DASH: u32 = 3;
pub const TF_LS_SQUIGGLE: u32 = 4;

pub const TF_ATTR_INPUT: u32 = 0;
pub const TF_ATTR_TARGET_CONVERTED: u32 = 1;
pub const TF_ATTR_CONVERTED: u32 = 2;

// ITfCandidateListUIElement update flags (`msctf.h`)
pub const TF_CLUIE_DOCUMENTMGR: DWORD = 0x0001;
pub const TF_CLUIE_COUNT: DWORD = 0x0002;
pub const TF_CLUIE_SELECTION: DWORD = 0x0004;
pub const TF_CLUIE_STRING: DWORD = 0x0008;
pub const TF_CLUIE_PAGEINDEX: DWORD = 0x0010;
pub const TF_CLUIE_CURRENTPAGE: DWORD = 0x0020;

// RequestEditSession flags (`msctf.h`)
pub const TF_ES_ASYNCDONTCARE: DWORD = 0x0;
pub const TF_ES_SYNC: DWORD = 0x1;
pub const TF_ES_READ: DWORD = 0x2;
pub const TF_ES_READWRITE: DWORD = 0x6;
pub const TF_ES_ASYNC: DWORD = 0x8;

// InsertTextAtSelection flags (`msctf.h`)
pub const TF_IAS_NOQUERY: DWORD = 0x1;
pub const TF_IAS_QUERYONLY: DWORD = 0x2;

// TfAnchor (`msctf.h`)
pub const TF_ANCHOR_START: u32 = 0;
pub const TF_ANCHOR_END: u32 = 1;

// TfActiveSelEnd (`msctf.h`)
pub const TF_AE_NONE: u32 = 0;
pub const TF_AE_START: u32 = 1;
pub const TF_AE_END: u32 = 2;

// TF_MOD_* flags for `TF_PRESERVEDKEY` (`msctf.h`)
pub const TF_MOD_ALT: u32 = 0x0001;
pub const TF_MOD_CONTROL: u32 = 0x0002;
pub const TF_MOD_SHIFT: u32 = 0x0004;
pub const TF_MOD_IGNORE_ALL_MODIFIER: u32 = 0x0400;

// ITfInputProcessorProfileMgr constants (`msctf.h`)
pub const TF_PROFILETYPE_INPUTPROCESSOR: DWORD = 0x0001;
pub const TF_RIP_FLAG_FREEUNUSEDLIBRARIES: DWORD = 0x0000_0001;
pub const TF_IPPMF_FORPROCESS: DWORD = 0x1000_0000;
pub const TF_IPPMF_FORSESSION: DWORD = 0x2000_0000;
pub const TF_IPPMF_ENABLEPROFILE: DWORD = 0x0000_0001;
pub const TF_IPPMF_DISABLEPROFILE: DWORD = 0x0000_0002;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TF_PRESERVEDKEY {
    pub uVKey: u32,
    pub uModifiers: u32,
}

// Standard COM & MSCTF Interface / Class GUIDs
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

pub const IID_ITF_DOCUMENT_MGR: Guid = Guid::new(
    0xAA80_E7F4,
    0x2021,
    0x11D2,
    [0x93, 0xE0, 0x00, 0x60, 0xB0, 0x67, 0xB8, 0x6E],
);

pub const IID_ITF_CONTEXT: Guid = Guid::new(
    0xAA80_E7FD,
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

pub const IID_ITF_KEYSTROKE_MGR: Guid = Guid::new(
    0xAA80_E7F0,
    0x2021,
    0x11D2,
    [0x93, 0xE0, 0x00, 0x60, 0xB0, 0x67, 0xB8, 0x6E],
);

pub const IID_ITF_KEY_EVENT_SINK: Guid = Guid::new(
    0xAA80_E7F5,
    0x2021,
    0x11D2,
    [0x93, 0xE0, 0x00, 0x60, 0xB0, 0x67, 0xB8, 0x6E],
);

pub const IID_ITF_EDIT_SESSION: Guid = Guid::new(
    0xAA80_E803,
    0x2021,
    0x11D2,
    [0x93, 0xE0, 0x00, 0x60, 0xB0, 0x67, 0xB8, 0x6E],
);

pub const IID_ITF_RANGE: Guid = Guid::new(
    0xAA80_E7FF,
    0x2021,
    0x11D2,
    [0x93, 0xE0, 0x00, 0x60, 0xB0, 0x67, 0xB8, 0x6E],
);

pub const IID_ITF_INSERT_AT_SELECTION: Guid = Guid::new(
    0x55CE_16BA,
    0x3014,
    0x41C1,
    [0x9C, 0xEB, 0xFA, 0xDE, 0x14, 0x46, 0xAC, 0x6C],
);

pub const IID_ITF_CONTEXT_COMPOSITION: Guid = Guid::new(
    0xD40C_8AAE,
    0xAC92,
    0x4FC7,
    [0x9A, 0x11, 0x0E, 0xE0, 0xE2, 0x3A, 0xA3, 0x9B],
);

pub const IID_ITF_COMPOSITION: Guid = Guid::new(
    0x2016_8D64,
    0x5A8F,
    0x4A5A,
    [0xB7, 0xBD, 0xCF, 0xA2, 0x9F, 0x4D, 0x0F, 0xD9],
);

pub const IID_ITF_COMPOSITION_SINK: Guid = Guid::new(
    0xA781_718C,
    0x579A,
    0x4B15,
    [0xA2, 0x80, 0x32, 0xB8, 0x57, 0x7A, 0xCC, 0x5E],
);

pub const IID_ITF_CONTEXT_VIEW: Guid = Guid::new(
    0x2433_BF8E,
    0x0F9B,
    0x435C,
    [0xBA, 0x2C, 0x18, 0x06, 0x11, 0x97, 0x8C, 0x30],
);

pub const CLSID_TF_INPUT_PROCESSOR_PROFILES: Guid = Guid::new(
    0x33C5_3A50,
    0xF456,
    0x4884,
    [0xB0, 0x49, 0x85, 0xFD, 0x64, 0x3E, 0xCF, 0xED],
);

pub const IID_ITF_INPUT_PROCESSOR_PROFILES: Guid = Guid::new(
    0x1F02_B6C5,
    0x7842,
    0x4EE6,
    [0x8A, 0x0B, 0x9A, 0x24, 0x18, 0x3A, 0x95, 0xCA],
);

pub const IID_ITF_INPUT_PROCESSOR_PROFILE_MGR: Guid = Guid::new(
    0x71C6_E74C,
    0x0F28,
    0x11D8,
    [0xA8, 0x2A, 0x00, 0x06, 0x5B, 0x84, 0x43, 0x5C],
);

pub const CLSID_TF_CATEGORY_MGR: Guid = Guid::new(
    0xA4B5_44A1,
    0x438D,
    0x4B41,
    [0x93, 0x25, 0x86, 0x95, 0x23, 0xE2, 0xD6, 0xC7],
);

pub const IID_ITF_CATEGORY_MGR: Guid = Guid::new(
    0xC3AC_EFB5,
    0xF69D,
    0x4905,
    [0x93, 0x8F, 0xFC, 0xAD, 0xCF, 0x4B, 0xE8, 0x30],
);

// Compartment GUIDs & IIDs (`msctf.h`)
pub const GUID_COMPARTMENT_KEYBOARD_OPENCLOSE: Guid = Guid::new(
    0x5827_3AAD,
    0x01BB,
    0x4164,
    [0x95, 0xC6, 0x75, 0x5B, 0xA0, 0xB5, 0x16, 0x2D],
);

pub const GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION: Guid = Guid::new(
    0xCCF0_5DD8,
    0x4A87,
    0x11D7,
    [0xA6, 0xE2, 0x00, 0x06, 0x5B, 0x84, 0x43, 0x5C],
);

pub const GUID_COMPARTMENT_KEYBOARD_INPUTMODE_SENTENCE: Guid = Guid::new(
    0xCCF0_5DD9,
    0x4A87,
    0x11D7,
    [0xA6, 0xE2, 0x00, 0x06, 0x5B, 0x84, 0x43, 0x5C],
);

pub const IID_ITF_COMPARTMENT_MGR: Guid = Guid::new(
    0x7DCF_57AC,
    0x18AD,
    0x438B,
    [0x82, 0x4D, 0x97, 0x9B, 0xFF, 0xB7, 0x4B, 0x7C],
);

pub const IID_ITF_COMPARTMENT: Guid = Guid::new(
    0xBB08_F7A9,
    0x607A,
    0x4384,
    [0x86, 0x23, 0x05, 0x68, 0x92, 0xB6, 0x43, 0x71],
);

pub const IID_ITF_COMPARTMENT_EVENT_SINK: Guid = Guid::new(
    0x743A_BD5F,
    0xF26D,
    0x48DF,
    [0x8C, 0xC5, 0x23, 0x84, 0x92, 0x41, 0x9B, 0x64],
);

// Property / InputScope / Attribute GUIDs & IIDs (`msctf.h` / `inputscope.h` / `tsattrs.h`)
pub const GUID_PROP_INPUTSCOPE: Guid = Guid::new(
    0x1713_DD5A,
    0x68E7,
    0x4A5B,
    [0x9A, 0xF6, 0x59, 0x2A, 0x59, 0x5C, 0x77, 0x8D],
);

pub const GUID_PROP_ATTRIBUTE: Guid = Guid::new(
    0x34B4_5670,
    0x7526,
    0x11D2,
    [0xA1, 0x47, 0x00, 0x10, 0x5A, 0x27, 0x99, 0xB5],
);

pub const TSATTRID_Text_VerticalWriting: Guid = Guid::new(
    0x6BBA_8195,
    0x046F,
    0x4EA9,
    [0xB3, 0x11, 0x97, 0xFD, 0x66, 0xC4, 0x27, 0x4B],
);

pub const IID_ITF_READONLY_PROPERTY: Guid = Guid::new(
    0x17D4_9A3D,
    0xF8B8,
    0x4B2F,
    [0xB2, 0x54, 0x52, 0x31, 0x9D, 0xD6, 0x4C, 0x53],
);

pub const IID_ITF_PROPERTY: Guid = Guid::new(
    0xE244_9660,
    0x9542,
    0x11D2,
    [0xBF, 0x46, 0x00, 0x10, 0x5A, 0x27, 0x99, 0xB5],
);

pub const IID_ITF_INPUT_SCOPE: Guid = Guid::new(
    0xFDE1_EAEE,
    0x6924,
    0x4CDF,
    [0x91, 0xE7, 0xDA, 0x38, 0xCF, 0xF5, 0x55, 0x9D],
);

// Display Attribute IIDs (`msctf.h`)
pub const IID_ITF_DISPLAY_ATTRIBUTE_PROVIDER: Guid = Guid::new(
    0xFEE4_7777,
    0x163C,
    0x4769,
    [0x99, 0x6A, 0x6E, 0x9C, 0x50, 0xAD, 0x8F, 0x54],
);

pub const IID_ITF_DISPLAY_ATTRIBUTE_INFO: Guid = Guid::new(
    0x7052_8852,
    0x2F26,
    0x4AEA,
    [0x8C, 0x96, 0x21, 0x51, 0x50, 0x57, 0x89, 0x32],
);

pub const IID_IENUM_TF_DISPLAY_ATTRIBUTE_INFO: Guid = Guid::new(
    0x7CEF_04D7,
    0xCB75,
    0x4E80,
    [0xA7, 0xAB, 0x5F, 0x51, 0xC7, 0x21, 0x8C, 0xD1],
);

// Function Provider & Reconversion IIDs (`ctffunc.h`)
pub const IID_ITF_FUNCTION_PROVIDER: Guid = Guid::new(
    0x101D_6610,
    0x0990,
    0x11D3,
    [0x8D, 0xF0, 0x00, 0x10, 0x5A, 0x27, 0x99, 0xB5],
);

pub const IID_ITF_FUNCTION: Guid = Guid::new(
    0xDB59_3490,
    0x098F,
    0x11D3,
    [0x8D, 0xF0, 0x00, 0x10, 0x5A, 0x27, 0x99, 0xB5],
);

pub const IID_ITF_FN_RECONVERSION: Guid = Guid::new(
    0x4CEA_93C0,
    0x0A58,
    0x11D3,
    [0x8D, 0xF0, 0x00, 0x10, 0x5A, 0x27, 0x99, 0xB5],
);

pub const GUID_SYSTEM_FUNCTIONPROVIDER: Guid = Guid::new(
    0x9A69_8BB0,
    0x0F21,
    0x11D3,
    [0x8D, 0xF1, 0x00, 0x10, 0x5A, 0x27, 0x99, 0xB5],
);

// UI-less / Fullscreen Game UIElement IIDs (`msctf.h`)
pub const IID_ITF_UI_ELEMENT_MGR: Guid = Guid::new(
    0xEA1E_A135,
    0x19DF,
    0x11D7,
    [0xA6, 0xD2, 0x00, 0x06, 0x5B, 0x84, 0x43, 0x5C],
);

pub const IID_ITF_UI_ELEMENT: Guid = Guid::new(
    0xEA1E_A137,
    0x19DF,
    0x11D7,
    [0xA6, 0xD2, 0x00, 0x06, 0x5B, 0x84, 0x43, 0x5C],
);

pub const IID_ITF_CANDIDATE_LIST_UI_ELEMENT: Guid = Guid::new(
    0xEA1E_A138,
    0x19DF,
    0x11D7,
    [0xA6, 0xD2, 0x00, 0x06, 0x5B, 0x84, 0x43, 0x5C],
);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TS_STATUS {
    pub dwDynamicFlags: DWORD,
    pub dwStaticFlags: DWORD,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union VARIANT_DATA {
    pub lVal: i32,
    pub punkVal: *mut c_void,
    pub _pad: [usize; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VARIANT {
    pub vt: VARTYPE,
    pub wReserved1: u16,
    pub wReserved2: u16,
    pub wReserved3: u16,
    pub data: VARIANT_DATA,
}

impl Default for VARIANT {
    fn default() -> Self {
        Self::empty()
    }
}

impl VARIANT {
    pub const fn empty() -> Self {
        Self {
            vt: VT_EMPTY,
            wReserved1: 0,
            wReserved2: 0,
            wReserved3: 0,
            data: VARIANT_DATA { _pad: [0; 2] },
        }
    }

    pub const fn from_i4(val: i32) -> Self {
        Self {
            vt: VT_I4,
            wReserved1: 0,
            wReserved2: 0,
            wReserved3: 0,
            data: VARIANT_DATA { lVal: val },
        }
    }

    pub const fn as_i4(&self) -> Option<i32> {
        if self.vt == VT_I4 {
            Some(unsafe { self.data.lVal })
        } else {
            None
        }
    }

    pub const fn as_unknown(&self) -> Option<*mut c_void> {
        if self.vt == VT_UNKNOWN {
            Some(unsafe { self.data.punkVal })
        } else {
            None
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TF_DA_COLOR {
    pub r#type: u32,
    pub value: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TF_DISPLAYATTRIBUTE {
    pub crText: TF_DA_COLOR,
    pub crBk: TF_DA_COLOR,
    pub lsStyle: u32,
    pub fBoldLine: BOOL,
    pub crLine: TF_DA_COLOR,
    pub bAttr: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TsfRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TF_SELECTIONSTYLE {
    pub ase: u32,
    pub fInterimChar: BOOL,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TF_SELECTION {
    pub range: *mut ITfRange,
    pub style: TF_SELECTIONSTYLE,
}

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
pub struct IUnknown {
    pub lp_vtbl: *const IUnknownVtbl,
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
pub struct ITfKeyEventSinkVtbl {
    pub base: IUnknownVtbl,
    pub on_set_focus: unsafe extern "system" fn(this: *mut c_void, f_foreground: BOOL) -> HRESULT,
    pub on_test_key_down: unsafe extern "system" fn(
        this: *mut c_void,
        pic: *mut ITfContext,
        wparam: WPARAM,
        lparam: LPARAM,
        pf_eaten: *mut BOOL,
    ) -> HRESULT,
    pub on_test_key_up: unsafe extern "system" fn(
        this: *mut c_void,
        pic: *mut ITfContext,
        wparam: WPARAM,
        lparam: LPARAM,
        pf_eaten: *mut BOOL,
    ) -> HRESULT,
    pub on_key_down: unsafe extern "system" fn(
        this: *mut c_void,
        pic: *mut ITfContext,
        wparam: WPARAM,
        lparam: LPARAM,
        pf_eaten: *mut BOOL,
    ) -> HRESULT,
    pub on_key_up: unsafe extern "system" fn(
        this: *mut c_void,
        pic: *mut ITfContext,
        wparam: WPARAM,
        lparam: LPARAM,
        pf_eaten: *mut BOOL,
    ) -> HRESULT,
    pub on_preserved_key: unsafe extern "system" fn(
        this: *mut c_void,
        pic: *mut ITfContext,
        rguid: *const Guid,
        pf_eaten: *mut BOOL,
    ) -> HRESULT,
}

#[repr(C)]
pub struct ITfThreadFocusSinkVtbl {
    pub base: IUnknownVtbl,
    pub on_set_thread_focus: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
    pub on_kill_thread_focus: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
}

#[repr(C)]
pub struct ITfCompositionSinkVtbl {
    pub base: IUnknownVtbl,
    pub on_composition_terminated: unsafe extern "system" fn(
        this: *mut c_void,
        ec_write: TfEditCookie,
        p_composition: *mut ITfComposition,
    ) -> HRESULT,
}

#[repr(C)]
pub struct ITfEditSessionVtbl {
    pub base: IUnknownVtbl,
    pub do_edit_session: unsafe extern "system" fn(this: *mut c_void, ec: TfEditCookie) -> HRESULT,
}

#[repr(C)]
pub struct ITfThreadMgrVtbl {
    pub base: IUnknownVtbl,
    pub activate: unsafe extern "system" fn(this: *mut c_void, ptid: *mut TfClientId) -> HRESULT,
    pub deactivate: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
    pub create_document_mgr: *const c_void,
    pub enum_document_mgrs: *const c_void,
    pub get_focus: unsafe extern "system" fn(this: *mut c_void, ppdim: *mut *mut c_void) -> HRESULT,
    pub set_focus: *const c_void,
    pub associate_focus: *const c_void,
    pub is_thread_focus: *const c_void,
    pub get_function_provider: *const c_void,
    pub enum_function_providers: *const c_void,
    pub get_global_compartment: *const c_void,
}

#[repr(C)]
pub struct ITfThreadMgr {
    pub lp_vtbl: *const ITfThreadMgrVtbl,
}

#[repr(C)]
pub struct ITfDocumentMgrVtbl {
    pub base: IUnknownVtbl,
    pub create_context: *const c_void,
    pub push: *const c_void,
    pub pop: *const c_void,
    pub get_top:
        unsafe extern "system" fn(this: *mut c_void, ppic: *mut *mut ITfContext) -> HRESULT,
    pub get_base: *const c_void,
    pub enum_contexts: *const c_void,
}

#[repr(C)]
pub struct ITfDocumentMgr {
    pub lp_vtbl: *const ITfDocumentMgrVtbl,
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

#[repr(C)]
pub struct ITfKeystrokeMgrVtbl {
    pub base: IUnknownVtbl,
    pub advise_key_event_sink: unsafe extern "system" fn(
        this: *mut c_void,
        tid: TfClientId,
        psink: *mut c_void,
        f_foreground: BOOL,
    ) -> HRESULT,
    pub unadvise_key_event_sink:
        unsafe extern "system" fn(this: *mut c_void, tid: TfClientId) -> HRESULT,
    pub _unused_mid: [*const c_void; 7],
    pub preserve_key: unsafe extern "system" fn(
        this: *mut c_void,
        tid: TfClientId,
        rguid: *const Guid,
        prekey: *const TF_PRESERVEDKEY,
        pch_desc: *const u16,
        cch_desc: ULONG,
    ) -> HRESULT,
    pub unpreserve_key: unsafe extern "system" fn(
        this: *mut c_void,
        rguid: *const Guid,
        pprekey: *const TF_PRESERVEDKEY,
    ) -> HRESULT,
    pub _unused_tail: [*const c_void; 3],
}

#[repr(C)]
pub struct ITfKeystrokeMgr {
    pub lp_vtbl: *const ITfKeystrokeMgrVtbl,
}

#[repr(C)]
pub struct ITfContextVtbl {
    pub base: IUnknownVtbl,
    pub request_edit_session: unsafe extern "system" fn(
        this: *mut c_void,
        tid: TfClientId,
        pes: *mut c_void,
        dw_flags: DWORD,
        phr_session: *mut HRESULT,
    ) -> HRESULT,
    pub in_write_session: *const c_void,
    pub get_selection: unsafe extern "system" fn(
        this: *mut c_void,
        ec: TfEditCookie,
        ul_index: ULONG,
        ul_count: ULONG,
        p_selection: *mut TF_SELECTION,
        pc_fetched: *mut ULONG,
    ) -> HRESULT,
    pub set_selection: unsafe extern "system" fn(
        this: *mut c_void,
        ec: TfEditCookie,
        ul_count: ULONG,
        p_selection: *const TF_SELECTION,
    ) -> HRESULT,
    pub get_start: *const c_void,
    pub get_end: *const c_void,
    pub get_active_view:
        unsafe extern "system" fn(this: *mut c_void, pp_view: *mut *mut ITfContextView) -> HRESULT,
    pub enum_views: *const c_void,
    pub get_status: unsafe extern "system" fn(this: *mut c_void, pdcs: *mut TS_STATUS) -> HRESULT,
    pub get_property: unsafe extern "system" fn(
        this: *mut c_void,
        guid_prop: *const Guid,
        pp_prop: *mut *mut ITfProperty,
    ) -> HRESULT,
    pub get_app_property: unsafe extern "system" fn(
        this: *mut c_void,
        rclsid: *const Guid,
        pp_prop: *mut *mut ITfReadOnlyProperty,
    ) -> HRESULT,
    pub track_properties: *const c_void,
    pub enum_properties: *const c_void,
    pub get_document_mgr: *const c_void,
    pub create_range_backup: *const c_void,
}

#[repr(C)]
pub struct ITfContext {
    pub lp_vtbl: *const ITfContextVtbl,
}

#[repr(C)]
pub struct ITfInsertAtSelectionVtbl {
    pub base: IUnknownVtbl,
    pub insert_text_at_selection: unsafe extern "system" fn(
        this: *mut c_void,
        ec: TfEditCookie,
        dw_flags: DWORD,
        pch_text: *const u16,
        cch: i32,
        pp_range: *mut *mut ITfRange,
    ) -> HRESULT,
}

#[repr(C)]
pub struct ITfInsertAtSelection {
    pub lp_vtbl: *const ITfInsertAtSelectionVtbl,
}

#[repr(C)]
pub struct ITfContextCompositionVtbl {
    pub base: IUnknownVtbl,
    pub start_composition: unsafe extern "system" fn(
        this: *mut c_void,
        ec_write: TfEditCookie,
        p_composition_range: *mut ITfRange,
        p_sink: *mut c_void,
        pp_composition: *mut *mut ITfComposition,
    ) -> HRESULT,
    pub enum_compositions: *const c_void,
    pub find_composition: *const c_void,
    pub take_ownership: *const c_void,
}

#[repr(C)]
pub struct ITfContextComposition {
    pub lp_vtbl: *const ITfContextCompositionVtbl,
}

#[repr(C)]
pub struct ITfCompositionVtbl {
    pub base: IUnknownVtbl,
    pub get_range:
        unsafe extern "system" fn(this: *mut c_void, pp_range: *mut *mut ITfRange) -> HRESULT,
    pub shift_start: *const c_void,
    pub shift_end: *const c_void,
    pub end_composition:
        unsafe extern "system" fn(this: *mut c_void, ec_write: TfEditCookie) -> HRESULT,
}

#[repr(C)]
pub struct ITfComposition {
    pub lp_vtbl: *const ITfCompositionVtbl,
}

#[repr(C)]
pub struct ITfRangeVtbl {
    pub base: IUnknownVtbl,
    pub get_text: unsafe extern "system" fn(
        this: *mut c_void,
        ec: TfEditCookie,
        dw_flags: DWORD,
        pch_text: *mut u16,
        cch_max: ULONG,
        pcch: *mut ULONG,
    ) -> HRESULT,
    pub set_text: unsafe extern "system" fn(
        this: *mut c_void,
        ec: TfEditCookie,
        dw_flags: DWORD,
        pch_text: *const u16,
        cch: i32,
    ) -> HRESULT,
    pub get_formatted_text: *const c_void,
    pub get_embedded: *const c_void,
    pub insert_embedded: *const c_void,
    pub shift_start: unsafe extern "system" fn(
        this: *mut c_void,
        ec: TfEditCookie,
        cch_req: i32,
        pcch: *mut i32,
        p_halt: *const c_void,
    ) -> HRESULT,
    pub shift_end: unsafe extern "system" fn(
        this: *mut c_void,
        ec: TfEditCookie,
        cch_req: i32,
        pcch: *mut i32,
        p_halt: *const c_void,
    ) -> HRESULT,
    pub shift_start_to_range: *const c_void,
    pub shift_end_to_range: *const c_void,
    pub shift_start_region: *const c_void,
    pub shift_end_region: *const c_void,
    pub is_empty: *const c_void,
    pub collapse:
        unsafe extern "system" fn(this: *mut c_void, ec: TfEditCookie, a_pos: u32) -> HRESULT,
    pub is_equal_start: *const c_void,
    pub is_equal_end: *const c_void,
    pub compare_start: *const c_void,
    pub compare_end: *const c_void,
    pub adjust_for_insert: *const c_void,
    pub get_gravity: *const c_void,
    pub set_gravity: *const c_void,
    pub clone_range:
        unsafe extern "system" fn(this: *mut c_void, pp_clone: *mut *mut ITfRange) -> HRESULT,
    pub get_context: *const c_void,
}

#[repr(C)]
pub struct ITfRange {
    pub lp_vtbl: *const ITfRangeVtbl,
}

#[repr(C)]
pub struct ITfContextViewVtbl {
    pub base: IUnknownVtbl,
    pub get_range_from_point: *const c_void,
    pub get_text_ext: unsafe extern "system" fn(
        this: *mut c_void,
        ec: TfEditCookie,
        p_range: *mut ITfRange,
        prc: *mut TsfRect,
        pf_clipped: *mut BOOL,
    ) -> HRESULT,
    pub get_screen_ext: *const c_void,
    pub get_wnd: *const c_void,
}

#[repr(C)]
pub struct ITfContextView {
    pub lp_vtbl: *const ITfContextViewVtbl,
}

#[repr(C)]
pub struct ITfInputProcessorProfilesVtbl {
    pub base: IUnknownVtbl,
    pub register: unsafe extern "system" fn(this: *mut c_void, rclsid: *const Guid) -> HRESULT,
    pub unregister: unsafe extern "system" fn(this: *mut c_void, rclsid: *const Guid) -> HRESULT,
    pub add_language_profile: unsafe extern "system" fn(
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
    pub remove_language_profile: unsafe extern "system" fn(
        this: *mut c_void,
        rclsid: *const Guid,
        langid: WORD,
        guid_profile: *const Guid,
    ) -> HRESULT,
    pub enum_input_processor_info: *const c_void,
    pub get_default_language_profile: *const c_void,
    pub set_default_language_profile: unsafe extern "system" fn(
        this: *mut c_void,
        langid: WORD,
        rclsid: *const Guid,
        guid_profiles: *const Guid,
    ) -> HRESULT,
    pub activate_language_profile: unsafe extern "system" fn(
        this: *mut c_void,
        rclsid: *const Guid,
        langid: WORD,
        guid_profiles: *const Guid,
    ) -> HRESULT,
    pub get_active_language_profile: unsafe extern "system" fn(
        this: *mut c_void,
        rclsid: *const Guid,
        plangid: *mut WORD,
        pguid_profile: *mut Guid,
    ) -> HRESULT,
    pub _unused_mid: [*const c_void; 5],
    pub enable_language_profile: unsafe extern "system" fn(
        this: *mut c_void,
        rclsid: *const Guid,
        langid: WORD,
        guid_profile: *const Guid,
        f_enable: BOOL,
    ) -> HRESULT,
    pub is_enabled_language_profile: *const c_void,
    pub enable_language_profile_by_default: unsafe extern "system" fn(
        this: *mut c_void,
        rclsid: *const Guid,
        langid: WORD,
        guid_profile: *const Guid,
        f_enable: BOOL,
    ) -> HRESULT,
    pub substitute_keyboard_layout: *const c_void,
}

#[repr(C)]
pub struct ITfInputProcessorProfiles {
    pub lp_vtbl: *const ITfInputProcessorProfilesVtbl,
}

#[repr(C)]
pub struct ITfInputProcessorProfileMgrVtbl {
    pub base: IUnknownVtbl,
    pub activate_profile: unsafe extern "system" fn(
        this: *mut c_void,
        dw_profile_type: DWORD,
        langid: WORD,
        clsid: *const Guid,
        guid_profile: *const Guid,
        hkl: *mut c_void,
        dw_flags: DWORD,
    ) -> HRESULT,
    pub deactivate_profile: unsafe extern "system" fn(
        this: *mut c_void,
        dw_profile_type: DWORD,
        langid: WORD,
        clsid: *const Guid,
        guid_profile: *const Guid,
        hkl: *mut c_void,
        dw_flags: DWORD,
    ) -> HRESULT,
    pub _unused_mid: [*const c_void; 2],
    pub release_input_processor: unsafe extern "system" fn(
        this: *mut c_void,
        rclsid: *const Guid,
        dw_flags: DWORD,
    ) -> HRESULT,
    pub _unused_tail: [*const c_void; 3],
}

#[repr(C)]
pub struct ITfInputProcessorProfileMgr {
    pub lp_vtbl: *const ITfInputProcessorProfileMgrVtbl,
}

#[repr(C)]
pub struct ITfCategoryMgrVtbl {
    pub base: IUnknownVtbl,
    pub register_category: unsafe extern "system" fn(
        this: *mut c_void,
        rclsid: *const Guid,
        rcatid: *const Guid,
        rguid: *const Guid,
    ) -> HRESULT,
    pub unregister_category: unsafe extern "system" fn(
        this: *mut c_void,
        rclsid: *const Guid,
        rcatid: *const Guid,
        rguid: *const Guid,
    ) -> HRESULT,
    pub enum_categories_in_item: *const c_void,
    pub enum_items_in_category: *const c_void,
    pub register_guid_description: *const c_void,
    pub unregister_guid_description: *const c_void,
    pub get_guid_description: *const c_void,
    pub register_guid_dword: *const c_void,
    pub unregister_guid_dword: *const c_void,
    pub get_guid_dword: *const c_void,
    pub register_guid: unsafe extern "system" fn(
        this: *mut c_void,
        rguid: *const Guid,
        pguidatom: *mut TfGuidAtom,
    ) -> HRESULT,
    pub get_guid: unsafe extern "system" fn(
        this: *mut c_void,
        guidatom: TfGuidAtom,
        pguid: *mut Guid,
    ) -> HRESULT,
    pub is_equal_tf_guid_atom: *const c_void,
}

#[repr(C)]
pub struct ITfCategoryMgr {
    pub lp_vtbl: *const ITfCategoryMgrVtbl,
}

// Compartments (`msctf.h`)
#[repr(C)]
pub struct ITfCompartmentMgrVtbl {
    pub base: IUnknownVtbl,
    pub get_compartment: unsafe extern "system" fn(
        this: *mut c_void,
        rguid: *const Guid,
        ppcomp: *mut *mut ITfCompartment,
    ) -> HRESULT,
    pub clear_compartment:
        unsafe extern "system" fn(this: *mut c_void, tid: TfClientId, rguid: *const Guid) -> HRESULT,
    pub enum_compartments: *const c_void,
}

#[repr(C)]
pub struct ITfCompartmentMgr {
    pub lp_vtbl: *const ITfCompartmentMgrVtbl,
}

#[repr(C)]
pub struct ITfCompartmentVtbl {
    pub base: IUnknownVtbl,
    pub set_value: unsafe extern "system" fn(
        this: *mut c_void,
        tid: TfClientId,
        pvar_value: *const VARIANT,
    ) -> HRESULT,
    pub get_value: unsafe extern "system" fn(this: *mut c_void, pvar_value: *mut VARIANT) -> HRESULT,
}

#[repr(C)]
pub struct ITfCompartment {
    pub lp_vtbl: *const ITfCompartmentVtbl,
}

#[repr(C)]
pub struct ITfCompartmentEventSinkVtbl {
    pub base: IUnknownVtbl,
    pub on_change: unsafe extern "system" fn(this: *mut c_void, rguid: *const Guid) -> HRESULT,
}

// Properties & InputScope (`msctf.h` / `inputscope.h`)
#[repr(C)]
pub struct ITfReadOnlyPropertyVtbl {
    pub base: IUnknownVtbl,
    pub get_type: unsafe extern "system" fn(this: *mut c_void, pguid: *mut Guid) -> HRESULT,
    pub enum_ranges: *const c_void,
    pub get_value: unsafe extern "system" fn(
        this: *mut c_void,
        ec: TfEditCookie,
        p_range: *mut ITfRange,
        pvar_value: *mut VARIANT,
    ) -> HRESULT,
    pub get_context: *const c_void,
}

#[repr(C)]
pub struct ITfReadOnlyProperty {
    pub lp_vtbl: *const ITfReadOnlyPropertyVtbl,
}

#[repr(C)]
pub struct ITfPropertyVtbl {
    pub base: IUnknownVtbl,
    pub get_type: unsafe extern "system" fn(this: *mut c_void, pguid: *mut Guid) -> HRESULT,
    pub enum_ranges: *const c_void,
    pub get_value: unsafe extern "system" fn(
        this: *mut c_void,
        ec: TfEditCookie,
        p_range: *mut ITfRange,
        pvar_value: *mut VARIANT,
    ) -> HRESULT,
    pub get_context: *const c_void,
    pub find_range: *const c_void,
    pub set_value_store: *const c_void,
    pub set_value: unsafe extern "system" fn(
        this: *mut c_void,
        ec: TfEditCookie,
        p_range: *mut ITfRange,
        pvar_value: *const VARIANT,
    ) -> HRESULT,
    pub clear: unsafe extern "system" fn(
        this: *mut c_void,
        ec: TfEditCookie,
        p_range: *mut ITfRange,
    ) -> HRESULT,
}

#[repr(C)]
pub struct ITfProperty {
    pub lp_vtbl: *const ITfPropertyVtbl,
}

#[repr(C)]
pub struct ITfInputScopeVtbl {
    pub base: IUnknownVtbl,
    pub get_input_scopes: unsafe extern "system" fn(
        this: *mut c_void,
        pprg_input_scopes: *mut *mut u32,
        pc_count: *mut u32,
    ) -> HRESULT,
    pub get_phrase: *const c_void,
    pub get_regular_expression: *const c_void,
    pub get_srgs: *const c_void,
    pub get_word_list: *const c_void,
}

#[repr(C)]
pub struct ITfInputScope {
    pub lp_vtbl: *const ITfInputScopeVtbl,
}

// Display Attributes (`msctf.h`)
#[repr(C)]
pub struct ITfDisplayAttributeInfoVtbl {
    pub base: IUnknownVtbl,
    pub get_guid: unsafe extern "system" fn(this: *mut c_void, pguid: *mut Guid) -> HRESULT,
    pub get_description:
        unsafe extern "system" fn(this: *mut c_void, pbstr_desc: *mut *mut u16) -> HRESULT,
    pub get_attribute_info:
        unsafe extern "system" fn(this: *mut c_void, pda: *mut TF_DISPLAYATTRIBUTE) -> HRESULT,
    pub set_attribute_info:
        unsafe extern "system" fn(this: *mut c_void, pda: *const TF_DISPLAYATTRIBUTE) -> HRESULT,
    pub reset: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
}

#[repr(C)]
pub struct IEnumTfDisplayAttributeInfoVtbl {
    pub base: IUnknownVtbl,
    pub clone: unsafe extern "system" fn(
        this: *mut c_void,
        pp_enum: *mut *mut c_void,
    ) -> HRESULT,
    pub next: unsafe extern "system" fn(
        this: *mut c_void,
        ul_count: ULONG,
        rg_info: *mut *mut c_void,
        pc_fetched: *mut ULONG,
    ) -> HRESULT,
    pub reset: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
    pub skip: unsafe extern "system" fn(this: *mut c_void, ul_count: ULONG) -> HRESULT,
}

#[repr(C)]
pub struct ITfDisplayAttributeProviderVtbl {
    pub base: IUnknownVtbl,
    pub enum_display_attribute_info:
        unsafe extern "system" fn(this: *mut c_void, pp_enum: *mut *mut c_void) -> HRESULT,
    pub get_display_attribute_info: unsafe extern "system" fn(
        this: *mut c_void,
        guid: *const Guid,
        pp_info: *mut *mut c_void,
    ) -> HRESULT,
}

// Function Provider & Reconversion (`ctffunc.h`)
#[repr(C)]
pub struct ITfFunctionProviderVtbl {
    pub base: IUnknownVtbl,
    pub get_type: unsafe extern "system" fn(this: *mut c_void, pguid: *mut Guid) -> HRESULT,
    pub get_description:
        unsafe extern "system" fn(this: *mut c_void, pbstr_desc: *mut *mut u16) -> HRESULT,
    pub get_function: unsafe extern "system" fn(
        this: *mut c_void,
        rguid: *const Guid,
        riid: *const Guid,
        ppunk: *mut *mut c_void,
    ) -> HRESULT,
}

#[repr(C)]
pub struct ITfFnReconversionVtbl {
    pub base: IUnknownVtbl,
    pub get_display_name:
        unsafe extern "system" fn(this: *mut c_void, pbstr_name: *mut *mut u16) -> HRESULT,
    pub query_range: unsafe extern "system" fn(
        this: *mut c_void,
        p_range: *mut ITfRange,
        pp_new_range: *mut *mut ITfRange,
        pf_convertable: *mut BOOL,
    ) -> HRESULT,
    pub get_reconversion: unsafe extern "system" fn(
        this: *mut c_void,
        p_range: *mut ITfRange,
        pp_cand_list: *mut *mut c_void,
    ) -> HRESULT,
    pub reconvert:
        unsafe extern "system" fn(this: *mut c_void, p_range: *mut ITfRange) -> HRESULT,
}

// UIElement / CandidateListUIElement (`msctf.h`)
#[repr(C)]
pub struct ITfUIElementMgrVtbl {
    pub base: IUnknownVtbl,
    pub begin_ui_element: unsafe extern "system" fn(
        this: *mut c_void,
        p_element: *mut c_void,
        pb_show: *mut BOOL,
        pdw_ui_element_id: *mut DWORD,
    ) -> HRESULT,
    pub update_ui_element:
        unsafe extern "system" fn(this: *mut c_void, dw_ui_element_id: DWORD) -> HRESULT,
    pub end_ui_element:
        unsafe extern "system" fn(this: *mut c_void, dw_ui_element_id: DWORD) -> HRESULT,
    pub get_ui_element: *const c_void,
    pub enum_ui_elements: *const c_void,
    pub get_ui_element_count: *const c_void,
}

#[repr(C)]
pub struct ITfUIElementMgr {
    pub lp_vtbl: *const ITfUIElementMgrVtbl,
}

#[repr(C)]
pub struct ITfUIElementVtbl {
    pub base: IUnknownVtbl,
    pub get_description:
        unsafe extern "system" fn(this: *mut c_void, pbstr_desc: *mut *mut u16) -> HRESULT,
    pub get_guid: unsafe extern "system" fn(this: *mut c_void, pguid: *mut Guid) -> HRESULT,
    pub show: unsafe extern "system" fn(this: *mut c_void, b_show: BOOL) -> HRESULT,
    pub is_shown: unsafe extern "system" fn(this: *mut c_void, pb_show: *mut BOOL) -> HRESULT,
}

#[repr(C)]
pub struct ITfCandidateListUIElementVtbl {
    pub base: ITfUIElementVtbl,
    pub get_updated_flags:
        unsafe extern "system" fn(this: *mut c_void, pdw_flags: *mut DWORD) -> HRESULT,
    pub get_document_mgr: unsafe extern "system" fn(
        this: *mut c_void,
        ppdim: *mut *mut ITfDocumentMgr,
    ) -> HRESULT,
    pub get_count: unsafe extern "system" fn(this: *mut c_void, pu_count: *mut u32) -> HRESULT,
    pub get_selection:
        unsafe extern "system" fn(this: *mut c_void, pu_index: *mut u32) -> HRESULT,
    pub get_string: unsafe extern "system" fn(
        this: *mut c_void,
        u_index: u32,
        pstr: *mut *mut u16,
    ) -> HRESULT,
    pub get_page_index: unsafe extern "system" fn(
        this: *mut c_void,
        p_index: *mut u32,
        u_size: u32,
        pu_page_cnt: *mut u32,
    ) -> HRESULT,
    pub set_page_index: unsafe extern "system" fn(
        this: *mut c_void,
        p_index: *mut u32,
        u_page_cnt: u32,
    ) -> HRESULT,
    pub get_current_page:
        unsafe extern "system" fn(this: *mut c_void, pu_page: *mut u32) -> HRESULT,
}

#[repr(C)]
pub struct ITfCandidateListUIElement {
    pub lp_vtbl: *const ITfCandidateListUIElementVtbl,
}

// SAFETY: COM vtable structs are immutable tables of function pointers and null padding slots.
unsafe impl Sync for ITfThreadMgrVtbl {}
unsafe impl Sync for ITfDocumentMgrVtbl {}
unsafe impl Sync for ITfKeystrokeMgrVtbl {}
unsafe impl Sync for ITfContextVtbl {}
unsafe impl Sync for ITfContextCompositionVtbl {}
unsafe impl Sync for ITfCompositionVtbl {}
unsafe impl Sync for ITfRangeVtbl {}
unsafe impl Sync for ITfContextViewVtbl {}
unsafe impl Sync for ITfInputProcessorProfilesVtbl {}
unsafe impl Sync for ITfInputProcessorProfileMgrVtbl {}
unsafe impl Sync for ITfCategoryMgrVtbl {}
unsafe impl Sync for ITfCompartmentMgrVtbl {}
unsafe impl Sync for ITfCompartmentVtbl {}
unsafe impl Sync for ITfCompartmentEventSinkVtbl {}
unsafe impl Sync for ITfReadOnlyPropertyVtbl {}
unsafe impl Sync for ITfPropertyVtbl {}
unsafe impl Sync for ITfInputScopeVtbl {}
unsafe impl Sync for ITfDisplayAttributeInfoVtbl {}
unsafe impl Sync for IEnumTfDisplayAttributeInfoVtbl {}
unsafe impl Sync for ITfDisplayAttributeProviderVtbl {}
unsafe impl Sync for ITfFunctionProviderVtbl {}
unsafe impl Sync for ITfFnReconversionVtbl {}
unsafe impl Sync for ITfUIElementMgrVtbl {}
unsafe impl Sync for ITfUIElementVtbl {}
unsafe impl Sync for ITfCandidateListUIElementVtbl {}

/// Thin FFI wrapper calling `IUnknown::QueryInterface` on any COM interface pointer.
///
/// # Safety
/// If non-null, `unk` must point to a valid COM interface whose first pointer-sized field is an `IUnknownVtbl`.
pub unsafe fn com_query_interface(unk: *mut c_void, riid: &Guid) -> Result<*mut c_void, HRESULT> {
    if unk.is_null() {
        return Err(E_POINTER);
    }
    let vtbl = unsafe { &**(unk as *const *const IUnknownVtbl) };
    let mut out: *mut c_void = std::ptr::null_mut();
    let hr = unsafe { (vtbl.query_interface)(unk, riid, &mut out) };
    if hr >= 0 && !out.is_null() {
        Ok(out)
    } else {
        Err(if hr < 0 { hr } else { E_NOINTERFACE })
    }
}

/// Thin FFI wrapper calling `IUnknown::AddRef`.
///
/// # Safety
/// If non-null, `unk` must point to a valid COM interface whose first pointer-sized field is an `IUnknownVtbl`.
pub unsafe fn com_add_ref(unk: *mut c_void) {
    if !unk.is_null() {
        let vtbl = unsafe { &**(unk as *const *const IUnknownVtbl) };
        unsafe {
            (vtbl.add_ref)(unk);
        }
    }
}

/// Thin FFI wrapper calling `IUnknown::Release`.
///
/// # Safety
/// If non-null, `unk` must point to a valid COM interface whose first pointer-sized field is an `IUnknownVtbl`.
pub unsafe fn com_release(unk: *mut c_void) {
    if !unk.is_null() {
        let vtbl = unsafe { &**(unk as *const *const IUnknownVtbl) };
        unsafe {
            (vtbl.release)(unk);
        }
    }
}
