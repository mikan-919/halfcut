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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyAction {
    ToggleMode,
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

pub fn translate_keysym(keysym: u32, modifiers: u32, ime_active: bool) -> KeyAction {
    if is_toggle_keysym(keysym, modifiers) {
        return KeyAction::ToggleMode;
    }

    if !ime_active {
        return KeyAction::PassThrough;
    }

    if (modifiers & (CONTROL_MASK | MOD1_MASK)) != 0 {
        return KeyAction::PassThrough;
    }

    match keysym {
        XK_BACKSPACE => KeyAction::Forward(WireKey::Backspace),
        XK_TAB | XK_DOWN => KeyAction::Forward(WireKey::Tab),
        XK_RETURN => KeyAction::Forward(WireKey::Enter),
        XK_ESCAPE => KeyAction::Forward(WireKey::Escape),
        XK_SPACE => KeyAction::Forward(WireKey::Space),
        0x0021..=0x007e => KeyAction::Forward(WireKey::Char(keysym as u8 as char)),
        _ => KeyAction::PassThrough,
    }
}
