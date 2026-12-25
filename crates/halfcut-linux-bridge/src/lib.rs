//! X11/Wayland/IBus/Fcitx5 keysym translation and line-oriented stdio bridge for Halfcut.

#![forbid(unsafe_code)]

pub mod config;
pub mod keysym;
pub mod protocol;

pub use config::{
    HALFCUT_LINUX_BIN_NAME, HALFCUT_REPO_URL, generate_fcitx5_addon_conf,
    generate_ibus_component_xml,
};
pub use keysym::{
    CONTROL_MASK, JIS_KANA_KEYSYM_MAX, JIS_KANA_KEYSYM_MIN, KeyAction, LOCK_MASK, META_MASK,
    MOD1_MASK, MOD4_MASK, SHIFT_MASK, SUPER_MASK, UNICODE_KEYSYM_MAX, UNICODE_KEYSYM_MIN,
    XK_BACKSPACE, XK_DELETE, XK_DOWN, XK_EISU_TOGGLE, XK_END, XK_ESCAPE, XK_F6, XK_F7, XK_F8,
    XK_F9, XK_F10, XK_F11, XK_HANKAKU, XK_HENKAN, XK_HIRAGANA_KATAKANA, XK_HOME, XK_KANJI,
    XK_KP_0, XK_KP_1, XK_KP_2, XK_KP_3, XK_KP_4, XK_KP_5, XK_KP_6, XK_KP_7, XK_KP_8, XK_KP_9,
    XK_KP_ADD, XK_KP_DECIMAL, XK_KP_DIVIDE, XK_KP_ENTER, XK_KP_MULTIPLY, XK_KP_SEPARATOR,
    XK_KP_SPACE, XK_KP_SUBTRACT, XK_LEFT, XK_MUHENKAN, XK_PAGE_DOWN, XK_PAGE_UP, XK_RETURN,
    XK_RIGHT, XK_SPACE, XK_TAB, XK_UP, XK_ZENKAKU, XK_ZENKAKU_HANKAKU, has_super_or_meta,
    is_toggle_keysym, jis_kana_keysym_to_char, translate_keysym, translate_keysym_with_composing,
    translate_keysym_with_state,
};
pub use protocol::{BridgeBackend, IpcBridgeBackend, LinuxStdioBridge};
