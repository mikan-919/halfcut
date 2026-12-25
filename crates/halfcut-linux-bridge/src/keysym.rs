//! X11 / Wayland / IBus / Fcitx5 keysym constants and mapping to `halfcut_ipc::WireKey`.

use halfcut_ipc::WireKey;

pub const SHIFT_MASK: u32 = 1 << 0;
pub const LOCK_MASK: u32 = 1 << 1;
pub const CONTROL_MASK: u32 = 1 << 2;
pub const MOD1_MASK: u32 = 1 << 3;
pub const MOD4_MASK: u32 = 1 << 6;
pub const SUPER_MASK: u32 = 1 << 26;
pub const META_MASK: u32 = 1 << 28;

pub const XK_SPACE: u32 = 0x0020;
pub const XK_BACKSPACE: u32 = 0xff08;
pub const XK_TAB: u32 = 0xff09;
pub const XK_RETURN: u32 = 0xff0d;
pub const XK_ESCAPE: u32 = 0xff1b;
pub const XK_HOME: u32 = 0xff50;
pub const XK_LEFT: u32 = 0xff51;
pub const XK_UP: u32 = 0xff52;
pub const XK_RIGHT: u32 = 0xff53;
pub const XK_DOWN: u32 = 0xff54;
pub const XK_PAGE_UP: u32 = 0xff55;
pub const XK_PAGE_DOWN: u32 = 0xff56;
pub const XK_END: u32 = 0xff57;
pub const XK_DELETE: u32 = 0xffff;

pub const XK_KP_SPACE: u32 = 0xff80;
pub const XK_KP_ENTER: u32 = 0xff8d;
pub const XK_KP_MULTIPLY: u32 = 0xffaa;
pub const XK_KP_ADD: u32 = 0xffab;
pub const XK_KP_SEPARATOR: u32 = 0xffac;
pub const XK_KP_SUBTRACT: u32 = 0xffad;
pub const XK_KP_DECIMAL: u32 = 0xffae;
pub const XK_KP_DIVIDE: u32 = 0xffaf;
pub const XK_KP_0: u32 = 0xffb0;
pub const XK_KP_1: u32 = 0xffb1;
pub const XK_KP_2: u32 = 0xffb2;
pub const XK_KP_3: u32 = 0xffb3;
pub const XK_KP_4: u32 = 0xffb4;
pub const XK_KP_5: u32 = 0xffb5;
pub const XK_KP_6: u32 = 0xffb6;
pub const XK_KP_7: u32 = 0xffb7;
pub const XK_KP_8: u32 = 0xffb8;
pub const XK_KP_9: u32 = 0xffb9;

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

pub const UNICODE_KEYSYM_MIN: u32 = 0x0100_0000;
pub const UNICODE_KEYSYM_MAX: u32 = 0x0110_ffff;
pub const JIS_KANA_KEYSYM_MIN: u32 = 0x04a1;
pub const JIS_KANA_KEYSYM_MAX: u32 = 0x04df;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyAction {
    ToggleMode,
    SetMode(bool),
    Forward(WireKey),
    PassThrough,
}

pub fn has_super_or_meta(modifiers: u32) -> bool {
    (modifiers & (MOD4_MASK | SUPER_MASK | META_MASK)) != 0
}

pub fn is_toggle_keysym(keysym: u32, modifiers: u32) -> bool {
    if has_super_or_meta(modifiers) {
        return false;
    }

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

/// Converts X11 JIS kana keysyms (`0x04a1..=0x04df`) into Unicode hiragana/punctuation characters.
pub fn jis_kana_keysym_to_char(keysym: u32) -> Option<char> {
    let ch = match keysym {
        0x04a1 => '。',
        0x04a2 => '「',
        0x04a3 => '」',
        0x04a4 => '、',
        0x04a5 => '・',
        0x04a6 => 'を',
        0x04a7 => 'ぁ',
        0x04a8 => 'ぃ',
        0x04a9 => 'ぅ',
        0x04aa => 'ぇ',
        0x04ab => 'ぉ',
        0x04ac => 'ゃ',
        0x04ad => 'ゅ',
        0x04ae => 'ょ',
        0x04af => 'っ',
        0x04b0 => 'ー',
        0x04b1 => 'あ',
        0x04b2 => 'い',
        0x04b3 => 'う',
        0x04b4 => 'え',
        0x04b5 => 'お',
        0x04b6 => 'か',
        0x04b7 => 'き',
        0x04b8 => 'く',
        0x04b9 => 'け',
        0x04ba => 'こ',
        0x04bb => 'さ',
        0x04bc => 'し',
        0x04bd => 'す',
        0x04be => 'せ',
        0x04bf => 'そ',
        0x04c0 => 'た',
        0x04c1 => 'ち',
        0x04c2 => 'つ',
        0x04c3 => 'て',
        0x04c4 => 'と',
        0x04c5 => 'な',
        0x04c6 => 'に',
        0x04c7 => 'ぬ',
        0x04c8 => 'ね',
        0x04c9 => 'の',
        0x04ca => 'は',
        0x04cb => 'ひ',
        0x04cc => 'ふ',
        0x04cd => 'へ',
        0x04ce => 'ほ',
        0x04cf => 'ま',
        0x04d0 => 'み',
        0x04d1 => 'む',
        0x04d2 => 'め',
        0x04d3 => 'も',
        0x04d4 => 'や',
        0x04d5 => 'ゆ',
        0x04d6 => 'よ',
        0x04d7 => 'ら',
        0x04d8 => 'り',
        0x04d9 => 'る',
        0x04da => 'れ',
        0x04db => 'ろ',
        0x04dc => 'わ',
        0x04dd => 'ん',
        0x04de => '゛',
        0x04df => '゜',
        _ => return None,
    };
    Some(ch)
}

pub fn translate_keysym_with_state(
    keysym: u32,
    modifiers: u32,
    ime_active: bool,
    composing: bool,
    selecting: bool,
) -> KeyAction {
    if has_super_or_meta(modifiers) {
        return KeyAction::PassThrough;
    }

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

    if has_ctrl && !has_alt && !has_shift {
        if keysym == XK_BACKSPACE {
            return KeyAction::Forward(WireKey::UndoCommit);
        }
        if selecting && keysym == XK_DELETE {
            return KeyAction::Forward(WireKey::DeleteHistory);
        }
        if selecting && keysym == XK_DOWN {
            return KeyAction::Forward(WireKey::PartialCommit);
        }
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
                x if x == b';' as u32
                    || x == b':' as u32
                    || x == XK_RETURN
                    || x == XK_KP_ENTER =>
                {
                    return KeyAction::Forward(WireKey::CommitAscii);
                }
                _ => {}
            }
        }
        if !has_shift {
            match keysym {
                XK_RETURN | XK_KP_ENTER => return KeyAction::Forward(WireKey::Enter),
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
        XK_DELETE => KeyAction::Forward(WireKey::Delete),
        XK_HOME => KeyAction::Forward(WireKey::Home),
        XK_END => KeyAction::Forward(WireKey::End),
        XK_PAGE_UP => KeyAction::Forward(WireKey::PageUp),
        XK_PAGE_DOWN => KeyAction::Forward(WireKey::PageDown),
        XK_LEFT => {
            if has_shift {
                KeyAction::Forward(WireKey::ShiftLeft)
            } else {
                KeyAction::Forward(WireKey::Left)
            }
        }
        XK_RIGHT => {
            if has_shift {
                KeyAction::Forward(WireKey::ShiftRight)
            } else {
                KeyAction::Forward(WireKey::Right)
            }
        }
        XK_UP => KeyAction::Forward(WireKey::ShiftSpace),
        XK_TAB => {
            if has_shift {
                KeyAction::Forward(WireKey::ShiftSpace)
            } else {
                KeyAction::Forward(WireKey::Tab)
            }
        }
        XK_DOWN => KeyAction::Forward(WireKey::Tab),
        XK_RETURN | XK_KP_ENTER => KeyAction::Forward(WireKey::Enter),
        XK_ESCAPE => KeyAction::Forward(WireKey::Escape),
        XK_SPACE | XK_KP_SPACE => {
            if has_shift {
                KeyAction::Forward(WireKey::ShiftSpace)
            } else {
                KeyAction::Forward(WireKey::Space)
            }
        }
        XK_KP_0..=XK_KP_9 => {
            let digit = (b'0' + (keysym - XK_KP_0) as u8) as char;
            KeyAction::Forward(WireKey::Char(digit))
        }
        XK_KP_MULTIPLY => KeyAction::Forward(WireKey::Char('*')),
        XK_KP_ADD => KeyAction::Forward(WireKey::Char('+')),
        XK_KP_SEPARATOR => KeyAction::Forward(WireKey::Char(',')),
        XK_KP_SUBTRACT => KeyAction::Forward(WireKey::Char('-')),
        XK_KP_DECIMAL => KeyAction::Forward(WireKey::Char('.')),
        XK_KP_DIVIDE => KeyAction::Forward(WireKey::Char('/')),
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
        JIS_KANA_KEYSYM_MIN..=JIS_KANA_KEYSYM_MAX => match jis_kana_keysym_to_char(keysym) {
            Some(ch) => KeyAction::Forward(WireKey::KanaChar(ch)),
            None => KeyAction::PassThrough,
        },
        UNICODE_KEYSYM_MIN..=UNICODE_KEYSYM_MAX => {
            match char::from_u32(keysym - UNICODE_KEYSYM_MIN) {
                Some(ch) => KeyAction::Forward(WireKey::KanaChar(ch)),
                None => KeyAction::PassThrough,
            }
        }
        _ => KeyAction::PassThrough,
    }
}

pub fn translate_keysym_with_composing(
    keysym: u32,
    modifiers: u32,
    ime_active: bool,
    composing: bool,
) -> KeyAction {
    translate_keysym_with_state(keysym, modifiers, ime_active, composing, false)
}

pub fn translate_keysym(keysym: u32, modifiers: u32, ime_active: bool) -> KeyAction {
    translate_keysym_with_state(keysym, modifiers, ime_active, false, false)
}
