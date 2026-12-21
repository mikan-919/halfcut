use halfcut_ipc::WireKey;

pub const VK_BACK: u16 = 0x08;
pub const VK_TAB: u16 = 0x09;
pub const VK_RETURN: u16 = 0x0D;
pub const VK_SHIFT: u16 = 0x10;
pub const VK_CONTROL: u16 = 0x11;
pub const VK_MENU: u16 = 0x12;
pub const VK_CAPITAL: u16 = 0x14;
pub const VK_KANA: u16 = 0x15;
pub const VK_KANJI: u16 = 0x19;
pub const VK_ESCAPE: u16 = 0x1B;
pub const VK_CONVERT: u16 = 0x1C; // 変換 (Henkan)
pub const VK_NONCONVERT: u16 = 0x1D; // 無変換 (Muhenkan)
pub const VK_SPACE: u16 = 0x20;
pub const VK_UP: u16 = 0x26;
pub const VK_DOWN: u16 = 0x28;

pub const VK_0: u16 = 0x30;
pub const VK_1: u16 = 0x31;
pub const VK_9: u16 = 0x39;
pub const VK_A: u16 = 0x41;
pub const VK_Z: u16 = 0x5A;

pub const VK_F6: u16 = 0x75;
pub const VK_F7: u16 = 0x76;
pub const VK_F8: u16 = 0x77;
pub const VK_F9: u16 = 0x78;
pub const VK_F10: u16 = 0x79;
pub const VK_F11: u16 = 0x7A;

pub const VK_OEM_1: u16 = 0xBA; // US ';:' / JIS ':*'
pub const VK_OEM_PLUS: u16 = 0xBB; // US '=+' / JIS ';+'
pub const VK_OEM_COMMA: u16 = 0xBC; // ',<'
pub const VK_OEM_MINUS: u16 = 0xBD; // '-_' / JIS '-='
pub const VK_OEM_PERIOD: u16 = 0xBE; // '.>'
pub const VK_OEM_2: u16 = 0xBF; // '/?'
pub const VK_OEM_3: u16 = 0xC0; // US '`~' / JIS '@`'
pub const VK_OEM_4: u16 = 0xDB; // '[{'
pub const VK_OEM_5: u16 = 0xDC; // '\|'
pub const VK_OEM_6: u16 = 0xDD; // ']}'
pub const VK_OEM_7: u16 = 0xDE; // US ''"' / JIS '^~'
pub const VK_OEM_8: u16 = 0xDF;
pub const VK_OEM_102: u16 = 0xE2; // JIS 'ろ' ('\_') / ISO '<>'
pub const VK_OEM_ATTN: u16 = 0xF0; // JIS 英数 (CapsLock without Shift: VK_DBE_ALPHANUMERIC)
pub const VK_OEM_FINISH: u16 = 0xF1; // JIS カタカナ (Shift + ひらがな: VK_DBE_KATAKANA)
pub const VK_OEM_COPY: u16 = 0xF2; // JIS ひらがな (カタカナ/ひらがな/ローマ字: VK_DBE_HIRAGANA)
pub const VK_OEM_AUTO: u16 = 0xF3; // JIS 半角/全角 (VK_DBE_SBCSCHAR)
pub const VK_OEM_ENLW: u16 = 0xF4; // JIS 半角/全角 (VK_DBE_DBCSCHAR)
pub const VK_LCONTROL: u16 = 0xA2;
pub const VK_RCONTROL: u16 = 0xA3;

#[inline]
pub const fn is_ctrl_vk(vk: u16) -> bool {
    matches!(vk, VK_CONTROL | VK_LCONTROL | VK_RCONTROL)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyModifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub caps_lock: bool,
}

impl KeyModifiers {
    pub const fn none() -> Self {
        Self {
            shift: false,
            ctrl: false,
            alt: false,
            caps_lock: false,
        }
    }

    pub const fn shift() -> Self {
        Self {
            shift: true,
            ctrl: false,
            alt: false,
            caps_lock: false,
        }
    }

    pub const fn ctrl() -> Self {
        Self {
            shift: false,
            ctrl: true,
            alt: false,
            caps_lock: false,
        }
    }

    pub const fn alt() -> Self {
        Self {
            shift: false,
            ctrl: false,
            alt: true,
            caps_lock: false,
        }
    }

    /// Reads Win32 keyboard state array (`GetKeyboardState`, 256 bytes) into `KeyModifiers`.
    pub fn from_keyboard_state(state: &[u8; 256]) -> Self {
        Self {
            shift: (state[VK_SHIFT as usize] & 0x80) != 0,
            ctrl: (state[VK_CONTROL as usize] & 0x80) != 0,
            alt: (state[VK_MENU as usize] & 0x80) != 0,
            caps_lock: (state[VK_CAPITAL as usize] & 0x01) != 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyContext {
    pub ime_enabled: bool,
    pub composing: bool,
    pub selecting: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    ToggleIme,
    SetImeEnabled(bool),
    PassThrough,
    Handle(WireKey),
}

impl KeyAction {
    pub const fn should_eat(self) -> bool {
        !matches!(self, Self::PassThrough)
    }
}

/// Returns true when `vk` is a Japanese `半角/全角` (`Hankaku/Zenkaku`) virtual key
/// across both US (`VK_KANJI = 0x19`) and JIS 106/109 (`VK_OEM_AUTO = 0xF3` / `VK_OEM_ENLW = 0xF4`) layouts.
pub const fn is_hankaku_zenkaku_vk(vk: u16) -> bool {
    matches!(vk, VK_KANJI | VK_OEM_AUTO | VK_OEM_ENLW)
}

/// Returns true when the key chord toggles Japanese IME mode on/off:
/// - `VK_KANJI` / `VK_OEM_AUTO` / `VK_OEM_ENLW` (Hankaku/Zenkaku / Kanji key on US & JIS)
/// - `Alt + ~` (`Alt + VK_OEM_3`)
/// - `Ctrl + Space` (`Ctrl + VK_SPACE`)
pub const fn is_ime_toggle(vk: u16, mods: KeyModifiers) -> bool {
    if is_hankaku_zenkaku_vk(vk) {
        return true;
    }
    if vk == VK_OEM_3 && mods.alt && !mods.ctrl {
        return true;
    }
    if vk == VK_SPACE && mods.ctrl && !mods.alt {
        return true;
    }
    false
}

/// Returns true if `vk` is a printable character key candidate for Win32 `ToUnicode` layout translation.
pub const fn is_printable_vk_candidate(vk: u16) -> bool {
    matches!(
        vk,
        VK_0..=VK_9 | VK_A..=VK_Z | VK_OEM_1..=VK_OEM_8 | VK_OEM_102
    )
}

/// Maps a Windows virtual-key code and modifier state into a TSF `KeyAction`
/// using the built-in US-101 character fallback for printable keys.
pub fn map_vk_to_key(vk: u16, mods: KeyModifiers, ctx: KeyContext) -> KeyAction {
    map_vk_with_char(vk, mods, None, ctx)
}

/// Maps a Windows virtual-key code, modifier state, and optional Win32 `ToUnicode`-translated
/// layout character (resolving JIS 106/109 vs US 101/104 symbols accurately) into a TSF `KeyAction`.
///
/// During candidate selection (`ctx.selecting == true`), digit keys `VK_1..=VK_9`
/// map to `WireKey::Select(0..=8)` (0-based candidate index).
pub fn map_vk_with_char(
    vk: u16,
    mods: KeyModifiers,
    translated_char: Option<char>,
    ctx: KeyContext,
) -> KeyAction {
    // 1. Mid-composition Meltype-style `半角/全角` (`VK_KANJI` / JIS `0xF3`/`0xF4` / `Alt + ~`) flips active
    //    preedit between Japanese (`かな・漢字`) and Raw Half-width English (`生 ASCII`) without turning off IME!
    if ctx.ime_enabled
        && ctx.composing
        && (is_hankaku_zenkaku_vk(vk) || (vk == VK_OEM_3 && mods.alt && !mods.ctrl))
    {
        return KeyAction::Handle(WireKey::TogglePreeditLang);
    }

    // 2. Global IME ON/OFF toggle (`半角/全角` when Idle, `Alt + ~` when Idle, `Ctrl + Space` anytime)
    if is_ime_toggle(vk, mods) {
        return KeyAction::ToggleIme;
    }

    // 3. JIS / HHKB dedicated `無変換` (`VK_NONCONVERT`), `英数` (`VK_OEM_ATTN`),
    //    `変換` (`VK_CONVERT`), and `かな`/`カタカナ` (`VK_KANA`/`VK_OEM_COPY`/`VK_OEM_FINISH`):
    //    - During composition:
    //        `無変換` / `英数` -> Half-width English (`F10`), `Shift + 無変換` -> 1-stroke ASCII commit (`CommitAscii`)!
    //        `変換` -> Japanese conversion (`ForceJapanese`), `かな` -> Hiragana (`F6`), `Shift + かな` -> Katakana (`F7`)!
    //    - When Idle: `無変換` / `英数` switches to Direct ASCII (`SetImeEnabled(false)`),
    //                 `変換` / `かな` switches to Japanese mode (`SetImeEnabled(true)`)!
    if matches!(vk, VK_NONCONVERT | VK_OEM_ATTN) && !mods.ctrl && !mods.alt {
        if ctx.ime_enabled && ctx.composing {
            if mods.shift && vk == VK_NONCONVERT {
                return KeyAction::Handle(WireKey::CommitAscii);
            }
            return KeyAction::Handle(WireKey::F10);
        }
        return KeyAction::SetImeEnabled(false);
    }
    if matches!(vk, VK_CONVERT | VK_KANA | VK_OEM_COPY | VK_OEM_FINISH) && !mods.ctrl && !mods.alt {
        if ctx.ime_enabled && ctx.composing {
            return match vk {
                VK_OEM_FINISH => KeyAction::Handle(WireKey::F7),
                VK_KANA | VK_OEM_COPY if mods.shift => KeyAction::Handle(WireKey::F7),
                VK_KANA | VK_OEM_COPY => KeyAction::Handle(WireKey::F6),
                _ => KeyAction::Handle(WireKey::ForceJapanese),
            };
        }
        return KeyAction::SetImeEnabled(true);
    }

    if !ctx.ime_enabled {
        return KeyAction::PassThrough;
    }

    // 4. Standard Japanese IME & Meltype/Hayate home-row forced-conversion `Ctrl` shortcuts
    //    (active ONLY during composition so normal editor shortcuts like `Ctrl+C/V/J/K/L/T` work when Idle!):
    //    Supports BOTH US-101 (`;` = `VK_OEM_1`) and Japanese JIS-106/109 (`;` = `VK_OEM_PLUS`, `:` = `VK_OEM_1`):
    //    - `Ctrl + J` / `Ctrl + U` -> `F6` (強制ひらがな変換)
    //    - `Ctrl + K` / `Ctrl + I` -> `F7` (強制全角カタカナ変換)
    //    - `Ctrl + O`              -> `F8` (強制半角ｶﾀｶﾅ変換)
    //    - `Ctrl + L` / `Ctrl + P` -> `F9` (強制全角英数変換・連打で大文字/先頭大文字巡回)
    //    - `Ctrl + ;` / `Ctrl + :` / `Ctrl + T` (`VK_OEM_PLUS` | `VK_OEM_1` | `T`) -> `F10` (強制半角英字変換・大文字巡回)
    //    - `Ctrl + Shift + ;` / `Ctrl + Shift + :` / `Ctrl + Shift + Enter` -> `CommitAscii` (1打鍵で半角英字に即時確定)
    //    - `Ctrl + Enter` / `Ctrl + M` -> `Enter` (確定), `Ctrl + H` -> `Backspace`, `Ctrl + G` / `Ctrl + [` -> `Escape`
    if ctx.composing && mods.ctrl && !mods.alt {
        if mods.shift {
            match vk {
                x if x == b'J' as u16 || x == b'U' as u16 => {
                    return KeyAction::Handle(WireKey::CommitHiragana);
                }
                x if x == b'K' as u16 || x == b'I' as u16 => {
                    return KeyAction::Handle(WireKey::CommitKatakana);
                }
                x if x == b'O' as u16 => {
                    return KeyAction::Handle(WireKey::CommitHalfKatakana);
                }
                x if x == b'L' as u16 || x == b'P' as u16 => {
                    return KeyAction::Handle(WireKey::CommitFullAscii);
                }
                VK_OEM_1 | VK_OEM_PLUS | VK_RETURN => {
                    return KeyAction::Handle(WireKey::CommitAscii);
                }
                _ => {}
            }
        }
        if !mods.shift {
            match vk {
                VK_RETURN => return KeyAction::Handle(WireKey::Enter),
                x if x == b'M' as u16 => return KeyAction::Handle(WireKey::Enter),
                x if x == b'H' as u16 => return KeyAction::Handle(WireKey::Backspace),
                x if x == b'G' as u16 || x == VK_OEM_4 => {
                    return KeyAction::Handle(WireKey::Escape);
                }
                x if x == b'J' as u16 || x == b'U' as u16 => return KeyAction::Handle(WireKey::F6),
                x if x == b'K' as u16 || x == b'I' as u16 => return KeyAction::Handle(WireKey::F7),
                x if x == b'O' as u16 => return KeyAction::Handle(WireKey::F8),
                x if x == b'L' as u16 || x == b'P' as u16 => return KeyAction::Handle(WireKey::F9),
                x if x == b'T' as u16 || x == VK_OEM_1 || x == VK_OEM_PLUS => {
                    return KeyAction::Handle(WireKey::F10);
                }
                _ => {}
            }
        }
    }

    if mods.ctrl || mods.alt {
        return KeyAction::PassThrough;
    }

    if ctx.selecting && !mods.shift && (VK_1..=VK_9).contains(&vk) {
        return KeyAction::Handle(WireKey::Select((vk - VK_1) as u8));
    }

    match vk {
        VK_BACK => {
            if ctx.composing {
                KeyAction::Handle(WireKey::Backspace)
            } else {
                KeyAction::PassThrough
            }
        }
        VK_SPACE => {
            if ctx.composing {
                if mods.shift {
                    KeyAction::Handle(WireKey::ShiftSpace)
                } else {
                    KeyAction::Handle(WireKey::Space)
                }
            } else {
                KeyAction::PassThrough
            }
        }
        VK_TAB => {
            if ctx.composing {
                if mods.shift {
                    KeyAction::Handle(WireKey::ShiftSpace)
                } else {
                    KeyAction::Handle(WireKey::Tab)
                }
            } else {
                KeyAction::PassThrough
            }
        }
        VK_UP => {
            if ctx.selecting {
                KeyAction::Handle(WireKey::ShiftSpace)
            } else {
                KeyAction::PassThrough
            }
        }
        VK_DOWN => {
            if ctx.selecting {
                KeyAction::Handle(WireKey::Tab)
            } else {
                KeyAction::PassThrough
            }
        }
        VK_F6 if ctx.composing && !mods.shift => KeyAction::Handle(WireKey::F6),
        VK_F6 if ctx.composing && mods.shift => KeyAction::Handle(WireKey::CommitHiragana),
        VK_F7 if ctx.composing && !mods.shift => KeyAction::Handle(WireKey::F7),
        VK_F7 if ctx.composing && mods.shift => KeyAction::Handle(WireKey::CommitKatakana),
        VK_F8 if ctx.composing && !mods.shift => KeyAction::Handle(WireKey::F8),
        VK_F8 if ctx.composing && mods.shift => KeyAction::Handle(WireKey::CommitHalfKatakana),
        VK_F9 if ctx.composing && !mods.shift => KeyAction::Handle(WireKey::F9),
        VK_F9 if ctx.composing && mods.shift => KeyAction::Handle(WireKey::CommitFullAscii),
        VK_F10 if ctx.composing && !mods.shift => KeyAction::Handle(WireKey::F10),
        VK_F10 if ctx.composing && mods.shift => KeyAction::Handle(WireKey::CommitAscii),
        VK_F11 if ctx.composing => KeyAction::Handle(WireKey::CommitAscii),
        VK_RETURN => {
            if ctx.composing {
                KeyAction::Handle(WireKey::Enter)
            } else {
                KeyAction::PassThrough
            }
        }
        VK_ESCAPE => {
            if ctx.composing {
                KeyAction::Handle(WireKey::Escape)
            } else {
                KeyAction::PassThrough
            }
        }
        _ => {
            if is_printable_vk_candidate(vk)
                && let Some(ch) = translated_char
                && ('!'..='~').contains(&ch)
            {
                return KeyAction::Handle(WireKey::Char(ch));
            }
            match vk {
                VK_A..=VK_Z => {
                    let uppercase = mods.shift ^ mods.caps_lock;
                    let base = if uppercase { b'A' } else { b'a' };
                    let ch = (base + (vk - VK_A) as u8) as char;
                    KeyAction::Handle(WireKey::Char(ch))
                }
                VK_0..=VK_9 => {
                    let ch = if mods.shift {
                        match vk - VK_0 {
                            0 => ')',
                            1 => '!',
                            2 => '@',
                            3 => '#',
                            4 => '$',
                            5 => '%',
                            6 => '^',
                            7 => '&',
                            8 => '*',
                            9 => '(',
                            _ => unreachable!(),
                        }
                    } else {
                        (b'0' + (vk - VK_0) as u8) as char
                    };
                    KeyAction::Handle(WireKey::Char(ch))
                }
                VK_OEM_1 => KeyAction::Handle(WireKey::Char(if mods.shift { ':' } else { ';' })),
                VK_OEM_PLUS => KeyAction::Handle(WireKey::Char(if mods.shift { '+' } else { '=' })),
                VK_OEM_COMMA => {
                    KeyAction::Handle(WireKey::Char(if mods.shift { '<' } else { ',' }))
                }
                VK_OEM_MINUS => {
                    KeyAction::Handle(WireKey::Char(if mods.shift { '_' } else { '-' }))
                }
                VK_OEM_PERIOD => {
                    KeyAction::Handle(WireKey::Char(if mods.shift { '>' } else { '.' }))
                }
                VK_OEM_2 => KeyAction::Handle(WireKey::Char(if mods.shift { '?' } else { '/' })),
                VK_OEM_3 => KeyAction::Handle(WireKey::Char(if mods.shift { '~' } else { '`' })),
                VK_OEM_4 => KeyAction::Handle(WireKey::Char(if mods.shift { '{' } else { '[' })),
                VK_OEM_5 => KeyAction::Handle(WireKey::Char(if mods.shift { '|' } else { '\\' })),
                VK_OEM_6 => KeyAction::Handle(WireKey::Char(if mods.shift { '}' } else { ']' })),
                VK_OEM_7 => KeyAction::Handle(WireKey::Char(if mods.shift { '"' } else { '\'' })),
                VK_OEM_102 => KeyAction::Handle(WireKey::Char(if mods.shift { '_' } else { '\\' })),
                _ => KeyAction::PassThrough,
            }
        }
    }
}

/// Convenience helper returning only `Option<WireKey>` for callers that handle IME toggle separately.
pub fn map_vk_to_wire_key(vk: u16, mods: KeyModifiers, ctx: KeyContext) -> Option<WireKey> {
    match map_vk_to_key(vk, mods, ctx) {
        KeyAction::Handle(key) => Some(key),
        KeyAction::ToggleIme | KeyAction::SetImeEnabled(_) | KeyAction::PassThrough => None,
    }
}
