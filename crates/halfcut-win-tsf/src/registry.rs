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

/// Deterministic COM CLSID for the Halfcut TSF Text Input Processor.
pub const CLSID_HALFCUT_TIP: Guid = Guid::new(
    0x7A4C_5E10,
    0x9B31,
    0x4F2D,
    [0xA8, 0x62, 0x11, 0x48, 0x61, 0x6C, 0x66, 0x01],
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

/// Windows `LANGID` for Japanese (Japan).
pub const HALFCUT_LANGID_JA_JP: u16 = 0x0411;

pub const HALFCUT_TIP_NAME: &str = "Halfcut Japanese IME";
pub const HALFCUT_DLL_NAME: &str = "halfcut_win_tsf.dll";

/// Generates a Windows Registry Editor `.reg` script registering Halfcut under `HKCU`.
pub fn generate_registration_reg_script(dll_path: &str) -> String {
    let clsid = CLSID_HALFCUT_TIP.to_windows_guid_string();
    let profile = GUID_HALFCUT_PROFILE.to_windows_guid_string();
    let cat_keyboard = GUID_TFCAT_TIP_KEYBOARD.to_windows_guid_string();
    let langid = format!("0x{HALFCUT_LANGID_JA_JP:08X}");
    let escaped_dll = escape_reg_string(dll_path);

    format!(
        "Windows Registry Editor Version 5.00\r\n\
\r\n\
[HKEY_CURRENT_USER\\Software\\Classes\\CLSID\\{clsid}]\r\n\
@=\"{HALFCUT_TIP_NAME}\"\r\n\
\r\n\
[HKEY_CURRENT_USER\\Software\\Classes\\CLSID\\{clsid}\\InprocServer32]\r\n\
@=\"{escaped_dll}\"\r\n\
\"ThreadingModel\"=\"Apartment\"\r\n\
\r\n\
[HKEY_CURRENT_USER\\Software\\Microsoft\\CTF\\TIP\\{clsid}]\r\n\
\r\n\
[HKEY_CURRENT_USER\\Software\\Microsoft\\CTF\\TIP\\{clsid}\\LanguageProfile\\{langid}\\{profile}]\r\n\
\"Description\"=\"{HALFCUT_TIP_NAME}\"\r\n\
\"IconFile\"=\"{escaped_dll}\"\r\n\
\"IconIndex\"=dword:00000000\r\n\
\"Enable\"=dword:00000001\r\n\
\r\n\
[HKEY_CURRENT_USER\\Software\\Microsoft\\CTF\\TIP\\{clsid}\\Category\\Item\\{clsid}\\{cat_keyboard}]\r\n\
\r\n\
[HKEY_CURRENT_USER\\Software\\Microsoft\\CTF\\TIP\\{clsid}\\Category\\Category\\{cat_keyboard}\\{clsid}]\r\n"
    )
}

/// Generates a Windows Registry Editor `.reg` script removing Halfcut's `HKCU` registration.
pub fn generate_unregistration_reg_script() -> String {
    let clsid = CLSID_HALFCUT_TIP.to_windows_guid_string();
    format!(
        "Windows Registry Editor Version 5.00\r\n\
\r\n\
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
