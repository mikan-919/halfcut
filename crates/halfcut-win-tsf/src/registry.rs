use std::fmt;

/// Minimal ABI-compatible Win32 `GUID` layout (`#[repr(C)]`).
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

    /// Formats as canonical uppercase braced registry string:
    /// `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`.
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

impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_windows_guid_string())
    }
}

/// Legacy `0.1.0`..`0.1.6` COM CLSID for Halfcut TSF TIP (swept and unregistered automatically on upgrade).
pub const LEGACY_CLSID_HALFCUT_TIP_V010: Guid = Guid::new(
    0x7A4C_5E10,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x11, 0x48, 0x61, 0x6C, 0x66, 0x01],
);

/// Builds a deterministic version-scoped Halfcut TIP `CLSID` so Windows `combase.dll`
/// never serves a stale in-process cached `IClassFactory` from an older side-by-side DLL slot
/// inside already-running desktop applications after an update.
pub const fn tip_clsid_for_semver(major: u8, minor: u8, patch: u8) -> Guid {
    Guid::new(
        0x7A4C_5E10,
        0x9B31,
        0x4F2D,
        [0xA8, 0x62, 0x48, 0x61, 0x6C, major, minor, patch],
    )
}

/// Permanent stable COM CLSID for Halfcut TSF Text Input Processor (`halfcut_tsf_loader.dll` -> `halfcut_win_tsf.dll`).
///
/// Keeping a single permanent CLSID while delegating implementation loading to the two-tier
/// `halfcut_tsf_loader.dll` hot-swap proxy ensures Windows 10/11 `WinUserLanguageList` (`Win + Space`)
/// and already-running host processes never lose or orphan Halfcut across updates.
pub const CLSID_HALFCUT_TIP: Guid = LEGACY_CLSID_HALFCUT_TIP_V010;

/// Returns transient version-scoped Halfcut TIP CLSIDs (`0.1.7`..`0.1.15`) excluding the permanent
/// `CLSID_HALFCUT_TIP`, used to sweep temporary historical registrations on upgrade.
pub fn previous_halfcut_tip_clsids() -> Vec<Guid> {
    let mut out = Vec::with_capacity(9);
    for patch in 7..=15u8 {
        let cand = tip_clsid_for_semver(0, 1, patch);
        if cand != CLSID_HALFCUT_TIP {
            out.push(cand);
        }
    }
    out
}

/// Preserved-key GUIDs registered with `ITfKeystrokeMgr::PreserveKey` so Windows `msctf.dll`
/// delivers `F6`..`F11` (`Shift+F6`..`Shift+F10`), `Alt+~`, and `半角/全角` directly to Halfcut
/// without browser address-bar (`F6`) or caret-browsing (`F7`) interception during composition.
pub const GUID_PRESERVED_KEY_F6: Guid = Guid::new(
    0x7A4C_5E11,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x00, 0x06],
);

pub const GUID_PRESERVED_KEY_SHIFT_F6: Guid = Guid::new(
    0x7A4C_5E11,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x01, 0x06],
);

pub const GUID_PRESERVED_KEY_F7: Guid = Guid::new(
    0x7A4C_5E11,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x00, 0x07],
);

pub const GUID_PRESERVED_KEY_SHIFT_F7: Guid = Guid::new(
    0x7A4C_5E11,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x01, 0x07],
);

pub const GUID_PRESERVED_KEY_F8: Guid = Guid::new(
    0x7A4C_5E11,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x00, 0x08],
);

pub const GUID_PRESERVED_KEY_SHIFT_F8: Guid = Guid::new(
    0x7A4C_5E11,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x01, 0x08],
);

pub const GUID_PRESERVED_KEY_F9: Guid = Guid::new(
    0x7A4C_5E11,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x00, 0x09],
);

pub const GUID_PRESERVED_KEY_SHIFT_F9: Guid = Guid::new(
    0x7A4C_5E11,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x01, 0x09],
);

pub const GUID_PRESERVED_KEY_F10: Guid = Guid::new(
    0x7A4C_5E11,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x00, 0x10],
);

pub const GUID_PRESERVED_KEY_SHIFT_F10: Guid = Guid::new(
    0x7A4C_5E11,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x01, 0x10],
);

pub const GUID_PRESERVED_KEY_F11: Guid = Guid::new(
    0x7A4C_5E11,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x00, 0x11],
);

pub const GUID_PRESERVED_KEY_ALT_TILDE: Guid = Guid::new(
    0x7A4C_5E11,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x00, 0xC0],
);

pub const GUID_PRESERVED_KEY_KANJI: Guid = Guid::new(
    0x7A4C_5E11,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x00, 0x19],
);

/// Deterministic TSF language profile GUID for Japanese (`0x0411`).
pub const GUID_HALFCUT_PROFILE: Guid = Guid::new(
    0x7A4C_5E10,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x11, 0x48, 0x61, 0x6C, 0x66, 0x02],
);

/// Standard TSF keyboard TIP category (`GUID_TFCAT_TIP_KEYBOARD`).
pub const GUID_TFCAT_TIP_KEYBOARD: Guid = Guid::new(
    0x3474_5C63,
    0xB2F0,
    0x4784,
    [0x8B, 0x67, 0x5E, 0x12, 0xC8, 0x70, 0x1A, 0x31],
);

/// TSF capability: secure desktop / credential prompt support (`GUID_TFCAT_TIPCAP_SECUREMODE`).
pub const GUID_TFCAT_TIPCAP_SECUREMODE: Guid = Guid::new(
    0x49D2_F9CE,
    0x1F5E,
    0x11D7,
    [0xA6, 0xD3, 0x00, 0x06, 0x5B, 0x84, 0x43, 0x5C],
);

/// TSF capability: UIElement enabled (`GUID_TFCAT_TIPCAP_UIELEMENTENABLED`).
pub const GUID_TFCAT_TIPCAP_UIELEMENTENABLED: Guid = Guid::new(
    0x49D2_F9CF,
    0x1F5E,
    0x11D7,
    [0xA6, 0xD3, 0x00, 0x06, 0x5B, 0x84, 0x43, 0x5C],
);

/// TSF capability: input mode compartment (`GUID_TFCAT_TIPCAP_INPUTMODECOMPARTMENT`).
pub const GUID_TFCAT_TIPCAP_INPUTMODECOMPARTMENT: Guid = Guid::new(
    0xCCF0_5DD7,
    0x4A87,
    0x11D7,
    [0xA6, 0xE2, 0x00, 0x06, 0x5B, 0x84, 0x43, 0x5C],
);

/// TSF capability: COM-less activation (`GUID_TFCAT_TIPCAP_COMLESS`).
pub const GUID_TFCAT_TIPCAP_COMLESS: Guid = Guid::new(
    0x3642_15D9,
    0x75BC,
    0x11D7,
    [0xA6, 0xEF, 0x00, 0x06, 0x5B, 0x84, 0x43, 0x5C],
);

/// Windows 10/11 Modern/UWP/WebView2/WinUI3 Immersive support (`GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT`).
pub const GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT: Guid = Guid::new(
    0x13A0_16DF,
    0x560B,
    0x46CD,
    [0x94, 0x7A, 0x4C, 0x3A, 0xF1, 0xE0, 0xE3, 0x5D],
);

/// Windows 10/11 system tray IME indicator support (`GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT`).
pub const GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT: Guid = Guid::new(
    0x2550_4FB4,
    0x7BAB,
    0x4BC1,
    [0x9C, 0x69, 0xCF, 0x81, 0x89, 0x0F, 0x0E, 0xF5],
);

/// Display attribute provider category (`GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER`).
pub const GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER: Guid = Guid::new(
    0x046B_8C80,
    0x1647,
    0x40F7,
    [0x9B, 0x21, 0xB9, 0x3B, 0x81, 0xAA, 0xBC, 0x1B],
);

/// Halfcut display attribute GUID for active unconverted input (dotted underline).
pub const GUID_HALFCUT_ATTR_INPUT: Guid = Guid::new(
    0x7A4C_5E12,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x01, 0x01],
);

/// Halfcut display attribute GUID for converted non-focused segment (solid underline).
pub const GUID_HALFCUT_ATTR_CONVERTED: Guid = Guid::new(
    0x7A4C_5E12,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x01, 0x02],
);

/// Halfcut display attribute GUID for converted focused segment (bold solid underline).
pub const GUID_HALFCUT_ATTR_TARGET_CONVERTED: Guid = Guid::new(
    0x7A4C_5E12,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x01, 0x03],
);

/// Halfcut candidate list UI element GUID (`ITfUIElement::GetGUID`).
pub const GUID_HALFCUT_CANDIDATE_UIELEMENT: Guid = Guid::new(
    0x7A4C_5E13,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x48, 0x61, 0x6C, 0x66, 0x02, 0x01],
);

/// Full set of TSF categories required for Windows 10/11 Win32 + UWP/Modern apps.
pub const ALL_HALFCUT_TIP_CATEGORIES: &[Guid] = &[
    GUID_TFCAT_TIP_KEYBOARD,
    GUID_TFCAT_TIPCAP_SECUREMODE,
    GUID_TFCAT_TIPCAP_UIELEMENTENABLED,
    GUID_TFCAT_TIPCAP_INPUTMODECOMPARTMENT,
    GUID_TFCAT_TIPCAP_COMLESS,
    GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
    GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
    GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER,
];

/// Windows `LANGID` for Japanese (Japan).
pub const HALFCUT_LANGID_JA_JP: u16 = 0x0411;

pub const HALFCUT_TIP_NAME: &str = "Halfcut Japanese IME";
pub const HALFCUT_DLL_NAME: &str = "halfcut_win_tsf.dll";
pub const HALFCUT_LOADER_DLL_NAME: &str = "halfcut_tsf_loader.dll";

fn generate_reg_script_for_hive(hive: &str, dll_path: &str) -> String {
    let clsid = CLSID_HALFCUT_TIP.to_windows_guid_string();
    let profile = GUID_HALFCUT_PROFILE.to_windows_guid_string();
    let langid = format!("0x{HALFCUT_LANGID_JA_JP:08X}");
    let escaped_dll = escape_reg_string(dll_path);

    let mut out = format!(
        "Windows Registry Editor Version 5.00\r\n\
\r\n\
[{hive}\\Software\\Classes\\CLSID\\{clsid}]\r\n\
@=\"{HALFCUT_TIP_NAME}\"\r\n\
\r\n\
[{hive}\\Software\\Classes\\CLSID\\{clsid}\\InprocServer32]\r\n\
@=\"{escaped_dll}\"\r\n\
\"ThreadingModel\"=\"Apartment\"\r\n\
\r\n\
[{hive}\\Software\\Microsoft\\CTF\\TIP\\{clsid}]\r\n\
\r\n\
[{hive}\\Software\\Microsoft\\CTF\\TIP\\{clsid}\\LanguageProfile\\{langid}\\{profile}]\r\n\
\"Description\"=\"{HALFCUT_TIP_NAME}\"\r\n\
\"IconFile\"=\"{escaped_dll}\"\r\n\
\"IconIndex\"=dword:00000000\r\n\
\"Enable\"=dword:00000001\r\n"
    );

    for cat_guid in ALL_HALFCUT_TIP_CATEGORIES {
        let cat = cat_guid.to_windows_guid_string();
        out.push_str(&format!(
            "\r\n[{hive}\\Software\\Microsoft\\CTF\\TIP\\{clsid}\\Category\\Item\\{clsid}\\{cat}]\r\n\
\r\n[{hive}\\Software\\Microsoft\\CTF\\TIP\\{clsid}\\Category\\Category\\{cat}\\{clsid}]\r\n"
        ));
    }

    out
}

/// Generates a Windows Registry Editor `.reg` script registering Halfcut under `HKCU`.
pub fn generate_registration_reg_script(dll_path: &str) -> String {
    generate_reg_script_for_hive("HKEY_CURRENT_USER", dll_path)
}

/// Generates a system-wide Windows 10/11 `.reg` script registering Halfcut under `HKLM`
/// (recommended for UWP / Modern / Immersive app visibility).
pub fn generate_hklm_registration_reg_script(dll_path: &str) -> String {
    generate_reg_script_for_hive("HKEY_LOCAL_MACHINE", dll_path)
}

/// Generates a Windows Registry Editor `.reg` script removing Halfcut's `HKLM` and `HKCU` keys.
pub fn generate_unregistration_reg_script() -> String {
    let clsid = CLSID_HALFCUT_TIP.to_windows_guid_string();
    format!(
        "Windows Registry Editor Version 5.00\r\n\
\r\n\
[-HKEY_LOCAL_MACHINE\\Software\\Microsoft\\CTF\\TIP\\{clsid}]\r\n\
[-HKEY_LOCAL_MACHINE\\Software\\Classes\\CLSID\\{clsid}]\r\n\
[-HKEY_CURRENT_USER\\Software\\Microsoft\\CTF\\TIP\\{clsid}]\r\n\
[-HKEY_CURRENT_USER\\Software\\Classes\\CLSID\\{clsid}]\r\n"
    )
}

fn escape_reg_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out
}
