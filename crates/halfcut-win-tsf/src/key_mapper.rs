use halfcut_ipc::{WireImeConfig, WireInputMethod, WireKey, WireKeymapPreset, WireSpaceWidth};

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
pub const VK_PRIOR: u16 = 0x21; // Page Up
pub const VK_NEXT: u16 = 0x22; // Page Down
pub const VK_END: u16 = 0x23;
pub const VK_HOME: u16 = 0x24;
pub const VK_LEFT: u16 = 0x25;
pub const VK_UP: u16 = 0x26;
pub const VK_RIGHT: u16 = 0x27;
pub const VK_DOWN: u16 = 0x28;
pub const VK_DELETE: u16 = 0x2E;

pub const VK_0: u16 = 0x30;
pub const VK_1: u16 = 0x31;
pub const VK_2: u16 = 0x32;
pub const VK_3: u16 = 0x33;
pub const VK_4: u16 = 0x34;
pub const VK_5: u16 = 0x35;
pub const VK_6: u16 = 0x36;
pub const VK_7: u16 = 0x37;
pub const VK_8: u16 = 0x38;
pub const VK_9: u16 = 0x39;
pub const VK_A: u16 = 0x41;
pub const VK_Z: u16 = 0x5A;

pub const VK_LWIN: u16 = 0x5B;
pub const VK_RWIN: u16 = 0x5C;

pub const VK_NUMPAD0: u16 = 0x60;
pub const VK_NUMPAD1: u16 = 0x61;
pub const VK_NUMPAD2: u16 = 0x62;
pub const VK_NUMPAD3: u16 = 0x63;
pub const VK_NUMPAD4: u16 = 0x64;
pub const VK_NUMPAD5: u16 = 0x65;
pub const VK_NUMPAD6: u16 = 0x66;
pub const VK_NUMPAD7: u16 = 0x67;
pub const VK_NUMPAD8: u16 = 0x68;
pub const VK_NUMPAD9: u16 = 0x69;
pub const VK_MULTIPLY: u16 = 0x6A;
pub const VK_ADD: u16 = 0x6B;
pub const VK_SUBTRACT: u16 = 0x6D;
pub const VK_DECIMAL: u16 = 0x6E;
pub const VK_DIVIDE: u16 = 0x6F;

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
    pub win: bool,
    pub caps_lock: bool,
}

impl KeyModifiers {
    pub const fn none() -> Self {
        Self {
            shift: false,
            ctrl: false,
            alt: false,
            win: false,
            caps_lock: false,
        }
    }

    pub const fn shift() -> Self {
        Self {
            shift: true,
            ctrl: false,
            alt: false,
            win: false,
            caps_lock: false,
        }
    }

    pub const fn ctrl() -> Self {
        Self {
            shift: false,
            ctrl: true,
            alt: false,
            win: false,
            caps_lock: false,
        }
    }

    pub const fn alt() -> Self {
        Self {
            shift: false,
            ctrl: false,
            alt: true,
            win: false,
            caps_lock: false,
        }
    }

    pub const fn win() -> Self {
        Self {
            shift: false,
            ctrl: false,
            alt: false,
            win: true,
            caps_lock: false,
        }
    }

    /// Reads Win32 keyboard state array (`GetKeyboardState`, 256 bytes) into `KeyModifiers`.
    pub fn from_keyboard_state(state: &[u8; 256]) -> Self {
        Self {
            shift: (state[VK_SHIFT as usize] & 0x80) != 0,
            ctrl: (state[VK_CONTROL as usize] & 0x80) != 0,
            alt: (state[VK_MENU as usize] & 0x80) != 0,
            win: (state[VK_LWIN as usize] & 0x80) != 0 || (state[VK_RWIN as usize] & 0x80) != 0,
            caps_lock: (state[VK_CAPITAL as usize] & 0x01) != 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyContext {
    pub ime_enabled: bool,
    pub composing: bool,
    pub selecting: bool,
    pub has_selection: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    ToggleIme,
    SetImeEnabled(bool),
    Reconvert,
    InsertLiteral(char),
    PassThrough,
    Handle(WireKey),
}

impl KeyAction {
    pub const fn should_eat(self) -> bool {
        !matches!(self, Self::PassThrough)
    }
}

/// Returns true when `exe_path_or_name` matches any entry in `excluded_apps`
/// (case-insensitive basename comparison, tolerating optional `.exe` suffix).
pub fn is_excluded_app(exe_path_or_name: &str, excluded_apps: &[String]) -> bool {
    if exe_path_or_name.is_empty() || excluded_apps.is_empty() {
        return false;
    }
    let base = exe_path_or_name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(exe_path_or_name)
        .trim();
    if base.is_empty() {
        return false;
    }
    let base_stem = strip_exe_suffix(base);
    excluded_apps.iter().any(|entry| {
        let e = entry
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(entry.as_str())
            .trim();
        if e.is_empty() {
            return false;
        }
        base.eq_ignore_ascii_case(e) || base_stem.eq_ignore_ascii_case(strip_exe_suffix(e))
    })
}

fn strip_exe_suffix(s: &str) -> &str {
    if s.len() >= 4 && s[s.len() - 4..].eq_ignore_ascii_case(".exe") {
        &s[..s.len() - 4]
    } else {
        s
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
///
/// Always returns `false` while either Windows key (`mods.win`) is held.
pub const fn is_ime_toggle(vk: u16, mods: KeyModifiers) -> bool {
    if mods.win {
        return false;
    }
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

/// Maps a Windows virtual-key code and Shift state to its JIS 106/109 Kana character.
pub const fn map_vk_to_jis_kana(vk: u16, shift: bool) -> Option<char> {
    match (vk, shift) {
        (VK_1, _) => Some('ぬ'),
        (VK_2, _) => Some('ふ'),
        (VK_3, false) => Some('あ'),
        (VK_3, true) => Some('ぁ'),
        (VK_4, false) => Some('う'),
        (VK_4, true) => Some('ぅ'),
        (VK_5, false) => Some('え'),
        (VK_5, true) => Some('ぇ'),
        (VK_6, false) => Some('お'),
        (VK_6, true) => Some('ぉ'),
        (VK_7, false) => Some('や'),
        (VK_7, true) => Some('ゃ'),
        (VK_8, false) => Some('ゆ'),
        (VK_8, true) => Some('ゅ'),
        (VK_9, false) => Some('よ'),
        (VK_9, true) => Some('ょ'),
        (VK_0, false) => Some('わ'),
        (VK_0, true) => Some('を'),
        (VK_OEM_MINUS, _) => Some('ほ'),
        (VK_OEM_7, _) => Some('へ'),
        (VK_OEM_5, _) => Some('ー'),
        (x, _) if x == b'Q' as u16 => Some('た'),
        (x, _) if x == b'W' as u16 => Some('て'),
        (x, false) if x == b'E' as u16 => Some('い'),
        (x, true) if x == b'E' as u16 => Some('ぃ'),
        (x, _) if x == b'R' as u16 => Some('す'),
        (x, _) if x == b'T' as u16 => Some('か'),
        (x, _) if x == b'Y' as u16 => Some('ん'),
        (x, _) if x == b'U' as u16 => Some('な'),
        (x, _) if x == b'I' as u16 => Some('に'),
        (x, _) if x == b'O' as u16 => Some('ら'),
        (x, _) if x == b'P' as u16 => Some('せ'),
        (VK_OEM_3, _) => Some('゛'),
        (VK_OEM_4, false) => Some('゜'),
        (VK_OEM_4, true) => Some('「'),
        (x, _) if x == b'A' as u16 => Some('ち'),
        (x, _) if x == b'S' as u16 => Some('と'),
        (x, _) if x == b'D' as u16 => Some('し'),
        (x, _) if x == b'F' as u16 => Some('は'),
        (x, _) if x == b'G' as u16 => Some('き'),
        (x, _) if x == b'H' as u16 => Some('く'),
        (x, _) if x == b'J' as u16 => Some('ま'),
        (x, _) if x == b'K' as u16 => Some('の'),
        (x, _) if x == b'L' as u16 => Some('り'),
        (VK_OEM_PLUS, _) => Some('れ'),
        (VK_OEM_1, _) => Some('け'),
        (VK_OEM_6, false) => Some('む'),
        (VK_OEM_6, true) => Some('」'),
        (x, false) if x == b'Z' as u16 => Some('つ'),
        (x, true) if x == b'Z' as u16 => Some('っ'),
        (x, _) if x == b'X' as u16 => Some('さ'),
        (x, _) if x == b'C' as u16 => Some('そ'),
        (x, _) if x == b'V' as u16 => Some('ひ'),
        (x, _) if x == b'B' as u16 => Some('こ'),
        (x, _) if x == b'N' as u16 => Some('み'),
        (x, _) if x == b'M' as u16 => Some('も'),
        (VK_OEM_COMMA, false) => Some('ね'),
        (VK_OEM_COMMA, true) => Some('、'),
        (VK_OEM_PERIOD, false) => Some('る'),
        (VK_OEM_PERIOD, true) => Some('。'),
        (VK_OEM_2, false) => Some('め'),
        (VK_OEM_2, true) => Some('・'),
        (VK_OEM_102, _) => Some('ろ'),
        _ => None,
    }
}

/// Maps a Windows virtual-key code and modifier state into a TSF `KeyAction`
/// using the built-in US-101 character fallback and default `WireImeConfig`.
pub fn map_vk_to_key(vk: u16, mods: KeyModifiers, ctx: KeyContext) -> KeyAction {
    map_vk_with_char(vk, mods, None, ctx)
}

/// Maps a Windows virtual-key code, modifier state, and optional Win32 `ToUnicode`-translated
/// layout character into a TSF `KeyAction` using default `WireImeConfig`.
pub fn map_vk_with_char(
    vk: u16,
    mods: KeyModifiers,
    translated_char: Option<char>,
    ctx: KeyContext,
) -> KeyAction {
    let cfg = WireImeConfig::default();
    map_vk_with_config(vk, mods, translated_char, ctx, &cfg)
}

/// Full configuration-aware key mapper supporting:
/// - Unconditional Win-key pass-through
/// - Full composition navigation/editing keys (`Left`, `Right`, `Shift+Left/Right`, `Home`, `End`, `Delete`, `PageUp`, `PageDown`, `Up`, `Down`, `Ctrl+Down` PartialCommit, `Ctrl+Delete` DeleteHistory)
/// - Numpad keys (digits, operators, `1..=9` candidate selection when selecting)
/// - Idle `Ctrl+Backspace` (`UndoCommit`), Idle `VK_CONVERT` with selection (`Reconvert`), Idle full-width `Space`
/// - `WireInputMethod::JisKana` and `WireKeymapPreset`
pub fn map_vk_with_config(
    vk: u16,
    mods: KeyModifiers,
    translated_char: Option<char>,
    ctx: KeyContext,
    config: &WireImeConfig,
) -> KeyAction {
    // 0. Never steal Windows shell shortcuts (Win+Space, Win+V, Win+R, Win+Shift+S, etc.).
    if mods.win {
        return KeyAction::PassThrough;
    }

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
        if vk == VK_CONVERT && !ctx.composing && ctx.has_selection {
            return KeyAction::Reconvert;
        }
        return KeyAction::SetImeEnabled(true);
    }

    if !ctx.ime_enabled {
        return KeyAction::PassThrough;
    }

    // 4. Idle `Ctrl + Backspace` triggers `UndoCommit` (controller executes only if a recent commit exists).
    if !ctx.composing && vk == VK_BACK && mods.ctrl && !mods.alt && !mods.shift {
        return KeyAction::Handle(WireKey::UndoCommit);
    }

    // 5. Mid-composition `Ctrl` shortcuts (never interfere with Idle host editor shortcuts!).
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
                VK_DELETE if ctx.selecting => return KeyAction::Handle(WireKey::DeleteHistory),
                VK_DOWN if ctx.selecting => return KeyAction::Handle(WireKey::PartialCommit),
                VK_RETURN => return KeyAction::Handle(WireKey::Enter),
                x if x == b'M' as u16 => return KeyAction::Handle(WireKey::Enter),
                x if x == b'H' as u16 => return KeyAction::Handle(WireKey::Backspace),
                x if x == b'G' as u16 || x == VK_OEM_4 => {
                    return KeyAction::Handle(WireKey::Escape);
                }
                x if x == b'Z' as u16
                    && matches!(
                        config.keymap_preset,
                        WireKeymapPreset::MsIme | WireKeymapPreset::Google
                    ) =>
                {
                    return KeyAction::Handle(WireKey::Escape);
                }
                x if config.keymap_preset == WireKeymapPreset::Atok && x == b'S' as u16 => {
                    return KeyAction::Handle(WireKey::Left);
                }
                x if config.keymap_preset == WireKeymapPreset::Atok && x == b'D' as u16 => {
                    return KeyAction::Handle(WireKey::Right);
                }
                x if config.keymap_preset == WireKeymapPreset::Atok && x == b'W' as u16 => {
                    return KeyAction::Handle(WireKey::Up);
                }
                x if config.keymap_preset == WireKeymapPreset::Atok && x == b'X' as u16 => {
                    return KeyAction::Handle(WireKey::Down);
                }
                x if config.keymap_preset == WireKeymapPreset::Atok && x == b'E' as u16 => {
                    return KeyAction::Handle(WireKey::F10);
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

    // 6. Candidate selection digits (top row `1..=9` and numpad `1..=9`)
    if ctx.selecting && !mods.shift {
        if (VK_1..=VK_9).contains(&vk) {
            return KeyAction::Handle(WireKey::Select((vk - VK_1) as u8));
        }
        if (VK_NUMPAD1..=VK_NUMPAD9).contains(&vk) {
            return KeyAction::Handle(WireKey::Select((vk - VK_NUMPAD1) as u8));
        }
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
            } else if config.space_width == WireSpaceWidth::Full {
                KeyAction::InsertLiteral('\u{3000}')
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
        VK_LEFT => {
            if ctx.composing {
                if mods.shift {
                    KeyAction::Handle(WireKey::ShiftLeft)
                } else {
                    KeyAction::Handle(WireKey::Left)
                }
            } else {
                KeyAction::PassThrough
            }
        }
        VK_RIGHT => {
            if ctx.composing {
                if mods.shift {
                    KeyAction::Handle(WireKey::ShiftRight)
                } else {
                    KeyAction::Handle(WireKey::Right)
                }
            } else {
                KeyAction::PassThrough
            }
        }
        VK_HOME => {
            if ctx.composing {
                KeyAction::Handle(WireKey::Home)
            } else {
                KeyAction::PassThrough
            }
        }
        VK_END => {
            if ctx.composing {
                KeyAction::Handle(WireKey::End)
            } else {
                KeyAction::PassThrough
            }
        }
        VK_DELETE => {
            if ctx.composing {
                KeyAction::Handle(WireKey::Delete)
            } else {
                KeyAction::PassThrough
            }
        }
        VK_PRIOR => {
            if ctx.composing {
                KeyAction::Handle(WireKey::PageUp)
            } else {
                KeyAction::PassThrough
            }
        }
        VK_NEXT => {
            if ctx.composing {
                KeyAction::Handle(WireKey::PageDown)
            } else {
                KeyAction::PassThrough
            }
        }
        VK_UP => {
            if ctx.composing {
                KeyAction::Handle(WireKey::Up)
            } else {
                KeyAction::PassThrough
            }
        }
        VK_DOWN => {
            if ctx.composing {
                KeyAction::Handle(WireKey::Down)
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
        // Numpad printable keys
        VK_NUMPAD0..=VK_NUMPAD9 => {
            let digit = (b'0' + (vk - VK_NUMPAD0) as u8) as char;
            KeyAction::Handle(WireKey::Char(digit))
        }
        VK_MULTIPLY => KeyAction::Handle(WireKey::Char('*')),
        VK_ADD => KeyAction::Handle(WireKey::Char('+')),
        VK_SUBTRACT => KeyAction::Handle(WireKey::Char('-')),
        VK_DECIMAL => KeyAction::Handle(WireKey::Char('.')),
        VK_DIVIDE => KeyAction::Handle(WireKey::Char('/')),
        _ => {
            if config.input_method == WireInputMethod::JisKana
                && let Some(kana) = map_vk_to_jis_kana(vk, mods.shift)
            {
                return KeyAction::Handle(WireKey::KanaChar(kana));
            }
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
        KeyAction::ToggleIme
        | KeyAction::SetImeEnabled(_)
        | KeyAction::Reconvert
        | KeyAction::InsertLiteral(_)
        | KeyAction::PassThrough => None,
    }
}
