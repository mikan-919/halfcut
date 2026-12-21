//! X11 / Wayland / IBus / Fcitx5 keysym constants and mapping to `halfcut_ipc::WireKey`.

use halfcut_ipc::WireKey;

pub const SHIFT_MASK: u32 = 1 << 0;
pub const LOCK_MASK: u32 = 1 << 1;
pub const CONTROL_MASK: u32 = 1 << 2;
pub const MOD1_MASK: u32 = 1 << 3;

pub const XK_SPACE: u32 = 0x0020;
pub const XK_BACKSPACE: u32 = 0xff08;
pub const XK_TAB: u32 = 0xff09;
pub const XK_RETURN: u32 = 0xff0d;
pub const XK_ESCAPE: u32 = 0xff1b;
pub const XK_LEFT: u32 = 0xff51;
pub const XK_UP: u32 = 0xff52;
pub const XK_RIGHT: u32 = 0xff53;
pub const XK_DOWN: u32 = 0xff54;

pub const XK_KANJI: u32 = 0xff21;
pub const XK_MUHENKAN: u32 = 0xff22;
pub const XK_HENKAN: u32 = 0xff23;
pub const XK_HIRAGANA_KATAKANA: u32 = 0xff27;
pub const XK_ZENKAKU: u32 = 0xff28;
pub const XK_HANKAKU: u32 = 0xff29;
pub const XK_ZENKAKU_HANKAKU: u32 = 0xff2a;
pub const XK_EISU_TOGGLE: u32 = 0xff30;
pub const XK_F6: u32 = 0xffc3;
pub const XK_F7: u32 = 0xffc4;
pub const XK_F8: u32 = 0xffc5;
pub const XK_F9: u32 = 0xffc6;
pub const XK_F10: u32 = 0xffc7;
pub const XK_F11: u32 = 0xffc8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyAction {
    ToggleMode,
    SetMode(bool),
    Forward(WireKey),
    PassThrough,
}

pub fn is_toggle_keysym(keysym: u32, modifiers: u32) -> bool {
    let has_ctrl = (modifiers & CONTROL_MASK) != 0;
    let has_alt = (modifiers & MOD1_MASK) != 0;

    if has_ctrl && !has_alt && keysym == XK_SPACE {
        return true;
    }

    matches!(
        keysym,
        XK_ZENKAKU_HANKAKU | XK_ZENKAKU | XK_HANKAKU | XK_HENKAN | XK_KANJI | XK_EISU_TOGGLE
    )
}

pub fn translate_keysym_with_composing(
    keysym: u32,
    modifiers: u32,
    ime_active: bool,
    composing: bool,
) -> KeyAction {
    let has_ctrl = (modifiers & CONTROL_MASK) != 0;
    let has_alt = (modifiers & MOD1_MASK) != 0;
    let has_shift = (modifiers & SHIFT_MASK) != 0;

    if ime_active
        && composing
        && !has_ctrl
        && (matches!(
            keysym,
            XK_ZENKAKU_HANKAKU | XK_ZENKAKU | XK_HANKAKU | XK_KANJI | XK_EISU_TOGGLE
        ) || (has_alt && (keysym == b'`' as u32 || keysym == b'~' as u32)))
    {
        return KeyAction::Forward(WireKey::TogglePreeditLang);
    }

    if !has_ctrl && !has_alt {
        if keysym == XK_MUHENKAN {
            return if ime_active && composing {
                KeyAction::Forward(WireKey::F10)
            } else {
                KeyAction::SetMode(false)
            };
        }
        if keysym == XK_HENKAN {
            return if ime_active && composing {
                KeyAction::Forward(WireKey::ForceJapanese)
            } else if ime_active {
                KeyAction::ToggleMode
            } else {
                KeyAction::SetMode(true)
            };
        }
        if keysym == XK_HIRAGANA_KATAKANA {
            return if ime_active && composing {
                KeyAction::Forward(WireKey::F6)
            } else {
                KeyAction::SetMode(true)
            };
        }
    }

    if is_toggle_keysym(keysym, modifiers) {
        return KeyAction::ToggleMode;
    }

    if !ime_active {
        return KeyAction::PassThrough;
    }

    if composing && has_ctrl && !has_alt {
        if has_shift {
            match keysym {
                x if x == b'j' as u32
                    || x == b'J' as u32
                    || x == b'u' as u32
                    || x == b'U' as u32 =>
                {
                    return KeyAction::Forward(WireKey::CommitHiragana);
                }
                x if x == b'k' as u32
                    || x == b'K' as u32
                    || x == b'i' as u32
                    || x == b'I' as u32 =>
                {
                    return KeyAction::Forward(WireKey::CommitKatakana);
                }
                x if x == b'o' as u32 || x == b'O' as u32 => {
                    return KeyAction::Forward(WireKey::CommitHalfKatakana);
                }
                x if x == b'l' as u32
                    || x == b'L' as u32
                    || x == b'p' as u32
                    || x == b'P' as u32 =>
                {
                    return KeyAction::Forward(WireKey::CommitFullAscii);
                }
                x if x == b';' as u32 || x == b':' as u32 || x == XK_RETURN => {
                    return KeyAction::Forward(WireKey::CommitAscii);
                }
                _ => {}
            }
        }
        if !has_shift {
            match keysym {
                XK_RETURN => return KeyAction::Forward(WireKey::Enter),
                x if x == b'j' as u32
                    || x == b'J' as u32
                    || x == b'u' as u32
                    || x == b'U' as u32 =>
                {
                    return KeyAction::Forward(WireKey::F6);
                }
                x if x == b'k' as u32
                    || x == b'K' as u32
                    || x == b'i' as u32
                    || x == b'I' as u32 =>
                {
                    return KeyAction::Forward(WireKey::F7);
                }
                x if x == b'o' as u32 || x == b'O' as u32 => {
                    return KeyAction::Forward(WireKey::F8);
                }
                x if x == b'l' as u32
                    || x == b'L' as u32
                    || x == b'p' as u32
                    || x == b'P' as u32 =>
                {
                    return KeyAction::Forward(WireKey::F9);
                }
                x if x == b't' as u32 || x == b'T' as u32 || x == b';' as u32 => {
                    return KeyAction::Forward(WireKey::F10);
                }
                _ => {}
            }
        }
    }

    if has_ctrl || has_alt {
        return KeyAction::PassThrough;
    }

    match keysym {
        XK_BACKSPACE => KeyAction::Forward(WireKey::Backspace),
        XK_UP => KeyAction::Forward(WireKey::ShiftSpace),
        XK_TAB => {
            if has_shift {
                KeyAction::Forward(WireKey::ShiftSpace)
            } else {
                KeyAction::Forward(WireKey::Tab)
            }
        }
        XK_DOWN => KeyAction::Forward(WireKey::Tab),
        XK_RETURN => KeyAction::Forward(WireKey::Enter),
        XK_ESCAPE => KeyAction::Forward(WireKey::Escape),
        XK_SPACE => {
            if has_shift {
                KeyAction::Forward(WireKey::ShiftSpace)
            } else {
                KeyAction::Forward(WireKey::Space)
            }
        }
        XK_F6 => {
            if composing && has_shift {
                KeyAction::Forward(WireKey::CommitHiragana)
            } else {
                KeyAction::Forward(WireKey::F6)
            }
        }
        XK_F7 => {
            if composing && has_shift {
                KeyAction::Forward(WireKey::CommitKatakana)
            } else {
                KeyAction::Forward(WireKey::F7)
            }
        }
        XK_F8 => {
            if composing && has_shift {
                KeyAction::Forward(WireKey::CommitHalfKatakana)
            } else {
                KeyAction::Forward(WireKey::F8)
            }
        }
        XK_F9 => {
            if composing && has_shift {
                KeyAction::Forward(WireKey::CommitFullAscii)
            } else {
                KeyAction::Forward(WireKey::F9)
            }
        }
        XK_F10 => {
            if has_shift {
                KeyAction::Forward(WireKey::CommitAscii)
            } else {
                KeyAction::Forward(WireKey::F10)
            }
        }
        XK_F11 if composing && !has_shift => KeyAction::Forward(WireKey::CommitAscii),
        0x0021..=0x007e => KeyAction::Forward(WireKey::Char(keysym as u8 as char)),
        _ => KeyAction::PassThrough,
    }
}

pub fn translate_keysym(keysym: u32, modifiers: u32, ime_active: bool) -> KeyAction {
    translate_keysym_with_composing(keysym, modifiers, ime_active, false)
}
