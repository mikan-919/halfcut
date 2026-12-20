//! X11/Wayland/IBus/Fcitx5 keysym translation and line-oriented stdio bridge for Halfcut.

#![forbid(unsafe_code)]

pub mod config;
pub mod keysym;
pub mod protocol;

pub use config::{generate_fcitx5_addon_conf, generate_ibus_component_xml};
pub use keysym::{
    CONTROL_MASK, KeyAction, LOCK_MASK, MOD1_MASK, SHIFT_MASK, XK_BACKSPACE, XK_DOWN,
    XK_EISU_TOGGLE, XK_ESCAPE, XK_HANKAKU, XK_HENKAN, XK_HIRAGANA_KATAKANA, XK_KANJI, XK_LEFT,
    XK_MUHENKAN, XK_RETURN, XK_RIGHT, XK_SPACE, XK_TAB, XK_UP, XK_ZENKAKU, XK_ZENKAKU_HANKAKU,
    is_toggle_keysym, translate_keysym, translate_keysym_with_composing,
};
pub use protocol::{BridgeBackend, IpcBridgeBackend, LinuxStdioBridge};
