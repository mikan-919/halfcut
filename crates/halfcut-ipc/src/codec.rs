#![forbid(unsafe_code)]

use std::io::{self, Read, Write};

use crate::{
    ForcedInputMode, IPC_MAGIC, IpcRequest, IpcResponse, MAX_FRAME_LEN, WireImeConfig, WireImeView,
    WireInputMethod, WireKey, WireKeymapPreset, WirePunctuationStyle, WireSegment, WireSpaceWidth,
    WireUserLexEntry, WireUserPos,
};

const MAX_STR_VEC_LEN: usize = 65_536;
const MAX_SEGMENT_VEC_LEN: usize = 4_096;
const MAX_USER_LEX_VEC_LEN: usize = 65_536;

const REQ_PING: u8 = 0x01;
const REQ_HANDLE_KEY: u8 = 0x02;
const REQ_CONVERT_ONCE: u8 = 0x03;
const REQ_COMMIT_EXPLICIT: u8 = 0x04;
const REQ_RESET_PREEDIT: u8 = 0x05;
const REQ_RESET_SESSION: u8 = 0x06;
const REQ_GET_STATS: u8 = 0x07;
const REQ_SAVE_DELTA: u8 = 0x08;
const REQ_SHUTDOWN: u8 = 0x09;
const REQ_GET_DAEMON_INFO: u8 = 0x0A;
const REQ_RELOAD_MODEL: u8 = 0x0B;
const REQ_GET_IME_MODE: u8 = 0x0C;
const REQ_SET_IME_MODE: u8 = 0x0D;
const REQ_TEACH_COMMIT: u8 = 0x0E;
const REQ_RESTORE_PREEDIT: u8 = 0x0F;
const REQ_GET_FORCED_INPUT_MODE: u8 = 0x10;
const REQ_SET_FORCED_INPUT_MODE: u8 = 0x11;
const REQ_AUTHENTICATE: u8 = 0x12;
const REQ_SET_SURROUNDING_TEXT: u8 = 0x13;
const REQ_SET_CLIENT_INCOGNITO: u8 = 0x14;
const REQ_RECONVERT: u8 = 0x15;
const REQ_DELETE_CANDIDATE_HISTORY: u8 = 0x16;
const REQ_RESET_LEARNING: u8 = 0x17;
const REQ_GET_CONFIG: u8 = 0x18;
const REQ_SET_CONFIG: u8 = 0x19;
const REQ_LIST_USER_LEXICON: u8 = 0x1A;
const REQ_ADD_USER_LEXICON_ENTRY: u8 = 0x1B;
const REQ_REMOVE_USER_LEXICON_ENTRY: u8 = 0x1C;
const REQ_IMPORT_USER_LEXICON: u8 = 0x1D;
const REQ_EXPORT_USER_LEXICON: u8 = 0x1E;

const RESP_PONG: u8 = 0x81;
const RESP_KEY_OUTCOME: u8 = 0x82;
const RESP_CANDIDATES: u8 = 0x83;
const RESP_STATS: u8 = 0x84;
const RESP_ACK: u8 = 0x85;
const RESP_ERROR: u8 = 0x86;
const RESP_DAEMON_INFO: u8 = 0x87;
const RESP_IME_MODE: u8 = 0x88;
const RESP_FORCED_INPUT_MODE: u8 = 0x89;
const RESP_CONFIG: u8 = 0x8A;
const RESP_USER_LEXICON: u8 = 0x8B;
const RESP_EXPORTED_TEXT: u8 = 0x8C;
const RESP_IMPORTED_COUNT: u8 = 0x8D;

const KEY_CHAR: u8 = 0x01;
const KEY_BACKSPACE: u8 = 0x02;
const KEY_SPACE: u8 = 0x03;
const KEY_TAB: u8 = 0x04;
const KEY_ENTER: u8 = 0x05;
const KEY_ESCAPE: u8 = 0x06;
const KEY_SELECT: u8 = 0x07;
const KEY_SHIFT_SPACE: u8 = 0x08;
const KEY_F6: u8 = 0x09;
const KEY_F7: u8 = 0x0A;
const KEY_F8: u8 = 0x0B;
const KEY_F9: u8 = 0x0C;
const KEY_F10: u8 = 0x0D;
const KEY_TOGGLE_PREEDIT_LANG: u8 = 0x0E;
const KEY_FORCE_JAPANESE: u8 = 0x0F;
const KEY_COMMIT_ASCII: u8 = 0x10;
const KEY_COMMIT_HIRAGANA: u8 = 0x11;
const KEY_COMMIT_KATAKANA: u8 = 0x12;
const KEY_COMMIT_HALF_KATAKANA: u8 = 0x13;
const KEY_COMMIT_FULL_ASCII: u8 = 0x14;
const KEY_LEFT: u8 = 0x15;
const KEY_RIGHT: u8 = 0x16;
const KEY_SHIFT_LEFT: u8 = 0x17;
const KEY_SHIFT_RIGHT: u8 = 0x18;
const KEY_HOME: u8 = 0x19;
const KEY_END: u8 = 0x1A;
const KEY_DELETE: u8 = 0x1B;
const KEY_PAGE_UP: u8 = 0x1C;
const KEY_PAGE_DOWN: u8 = 0x1D;
const KEY_UP: u8 = 0x1E;
const KEY_DOWN: u8 = 0x1F;
const KEY_PARTIAL_COMMIT: u8 = 0x20;
const KEY_UNDO_COMMIT: u8 = 0x21;
const KEY_DELETE_HISTORY: u8 = 0x22;
const KEY_KANA_CHAR: u8 = 0x23;

fn put_forced_mode(out: &mut Vec<u8>, mode: ForcedInputMode) {
    let tag = match mode {
        ForcedInputMode::Auto => 0,
        ForcedInputMode::Hiragana => 1,
        ForcedInputMode::Katakana => 2,
        ForcedInputMode::HalfKatakana => 3,
    };
    put_u8(out, tag);
}

fn put_input_method(out: &mut Vec<u8>, m: WireInputMethod) {
    let tag = match m {
        WireInputMethod::Romaji => 0,
        WireInputMethod::JisKana => 1,
    };
    put_u8(out, tag);
}

fn put_keymap_preset(out: &mut Vec<u8>, p: WireKeymapPreset) {
    let tag = match p {
        WireKeymapPreset::Halfcut => 0,
        WireKeymapPreset::MsIme => 1,
        WireKeymapPreset::Google => 2,
        WireKeymapPreset::Atok => 3,
    };
    put_u8(out, tag);
}

fn put_punctuation_style(out: &mut Vec<u8>, s: WirePunctuationStyle) {
    let tag = match s {
        WirePunctuationStyle::ToutenKuten => 0,
        WirePunctuationStyle::CommaPeriod => 1,
        WirePunctuationStyle::ToutenPeriod => 2,
        WirePunctuationStyle::CommaKuten => 3,
    };
    put_u8(out, tag);
}

fn put_space_width(out: &mut Vec<u8>, w: WireSpaceWidth) {
    let tag = match w {
        WireSpaceWidth::Context => 0,
        WireSpaceWidth::Half => 1,
        WireSpaceWidth::Full => 2,
    };
    put_u8(out, tag);
}

fn put_user_pos(out: &mut Vec<u8>, pos: WireUserPos) {
    let tag = match pos {
        WireUserPos::Noun => 0,
        WireUserPos::ProperNoun => 1,
        WireUserPos::SahenNoun => 2,
        WireUserPos::VerbGodanKa => 3,
        WireUserPos::VerbGodanGa => 4,
        WireUserPos::VerbGodanSa => 5,
        WireUserPos::VerbGodanTa => 6,
        WireUserPos::VerbGodanNa => 7,
        WireUserPos::VerbGodanBa => 8,
        WireUserPos::VerbGodanMa => 9,
        WireUserPos::VerbGodanRa => 10,
        WireUserPos::VerbGodanWa => 11,
        WireUserPos::VerbIchidan => 12,
        WireUserPos::AdjectiveI => 13,
        WireUserPos::AdjectiveNa => 14,
        WireUserPos::Adverb => 15,
        WireUserPos::Suppression => 16,
    };
    put_u8(out, tag);
}

fn put_u8(out: &mut Vec<u8>, v: u8) {
    out.push(v);
}

fn put_bool(out: &mut Vec<u8>, v: bool) {
    out.push(u8::from(v));
}

fn put_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let len = u32::try_from(bytes.len()).expect("string length exceeds u32::MAX");
    put_u32(out, len);
    out.extend_from_slice(bytes);
}

fn put_opt_str(out: &mut Vec<u8>, s: &Option<String>) {
    match s {
        Some(val) => {
            put_u8(out, 1);
            put_str(out, val);
        }
        None => put_u8(out, 0),
    }
}

fn put_str_vec(out: &mut Vec<u8>, items: &[String]) {
    let len = u32::try_from(items.len()).expect("vec length exceeds u32::MAX");
    put_u32(out, len);
    for item in items {
        put_str(out, item);
    }
}

fn put_segment(out: &mut Vec<u8>, seg: &WireSegment) {
    put_str(out, &seg.display);
    put_str(out, &seg.reading);
}

fn put_segment_vec(out: &mut Vec<u8>, items: &[WireSegment]) {
    let len = u32::try_from(items.len()).expect("segment vec length exceeds u32::MAX");
    put_u32(out, len);
    for item in items {
        put_segment(out, item);
    }
}

fn put_user_lex_entry(out: &mut Vec<u8>, entry: &WireUserLexEntry) {
    put_str(out, &entry.raw_key);
    put_str(out, &entry.reading_hira);
    put_str(out, &entry.surface);
    put_user_pos(out, entry.pos);
    put_str(out, &entry.comment);
    put_u32(out, entry.hits);
}

fn put_user_lex_vec(out: &mut Vec<u8>, items: &[WireUserLexEntry]) {
    let len = u32::try_from(items.len()).expect("user lex vec length exceeds u32::MAX");
    put_u32(out, len);
    for item in items {
        put_user_lex_entry(out, item);
    }
}

fn put_config(out: &mut Vec<u8>, cfg: &WireImeConfig) {
    put_bool(out, cfg.live_conversion);
    put_bool(out, cfg.auto_jpen);
    put_bool(out, cfg.prediction_enabled);
    put_bool(out, cfg.special_convert_enabled);
    put_bool(out, cfg.incognito_mode);
    put_bool(out, cfg.initial_ime_enabled);
    put_bool(out, cfg.ctrl_double_tap_teach);
    put_input_method(out, cfg.input_method);
    put_keymap_preset(out, cfg.keymap_preset);
    put_punctuation_style(out, cfg.punctuation_style);
    put_space_width(out, cfg.space_width);
    put_bool(out, cfg.show_annotations);
    put_u8(out, cfg.candidates_per_page);
    put_str_vec(out, &cfg.excluded_apps);
}

fn put_key(out: &mut Vec<u8>, key: WireKey) {
    match key {
        WireKey::Char(ch) => {
            put_u8(out, KEY_CHAR);
            put_u32(out, ch as u32);
        }
        WireKey::Backspace => put_u8(out, KEY_BACKSPACE),
        WireKey::Space => put_u8(out, KEY_SPACE),
        WireKey::ShiftSpace => put_u8(out, KEY_SHIFT_SPACE),
        WireKey::Tab => put_u8(out, KEY_TAB),
        WireKey::Enter => put_u8(out, KEY_ENTER),
        WireKey::Escape => put_u8(out, KEY_ESCAPE),
        WireKey::F6 => put_u8(out, KEY_F6),
        WireKey::F7 => put_u8(out, KEY_F7),
        WireKey::F8 => put_u8(out, KEY_F8),
        WireKey::F9 => put_u8(out, KEY_F9),
        WireKey::F10 => put_u8(out, KEY_F10),
        WireKey::CommitHiragana => put_u8(out, KEY_COMMIT_HIRAGANA),
        WireKey::CommitKatakana => put_u8(out, KEY_COMMIT_KATAKANA),
        WireKey::CommitHalfKatakana => put_u8(out, KEY_COMMIT_HALF_KATAKANA),
        WireKey::CommitFullAscii => put_u8(out, KEY_COMMIT_FULL_ASCII),
        WireKey::CommitAscii => put_u8(out, KEY_COMMIT_ASCII),
        WireKey::TogglePreeditLang => put_u8(out, KEY_TOGGLE_PREEDIT_LANG),
        WireKey::ForceJapanese => put_u8(out, KEY_FORCE_JAPANESE),
        WireKey::Select(idx) => {
            put_u8(out, KEY_SELECT);
            put_u8(out, idx);
        }
        WireKey::Left => put_u8(out, KEY_LEFT),
        WireKey::Right => put_u8(out, KEY_RIGHT),
        WireKey::ShiftLeft => put_u8(out, KEY_SHIFT_LEFT),
        WireKey::ShiftRight => put_u8(out, KEY_SHIFT_RIGHT),
        WireKey::Home => put_u8(out, KEY_HOME),
        WireKey::End => put_u8(out, KEY_END),
        WireKey::Delete => put_u8(out, KEY_DELETE),
        WireKey::PageUp => put_u8(out, KEY_PAGE_UP),
        WireKey::PageDown => put_u8(out, KEY_PAGE_DOWN),
        WireKey::Up => put_u8(out, KEY_UP),
        WireKey::Down => put_u8(out, KEY_DOWN),
        WireKey::PartialCommit => put_u8(out, KEY_PARTIAL_COMMIT),
        WireKey::UndoCommit => put_u8(out, KEY_UNDO_COMMIT),
        WireKey::DeleteHistory => put_u8(out, KEY_DELETE_HISTORY),
        WireKey::KanaChar(ch) => {
            put_u8(out, KEY_KANA_CHAR);
            put_u32(out, ch as u32);
        }
    }
}

fn put_view(out: &mut Vec<u8>, view: &WireImeView) {
    put_bool(out, view.composing);
    put_bool(out, view.selecting);
    put_bool(out, view.is_prediction);
    put_str(out, &view.raw_preedit);
    put_str(out, &view.display_preedit);
    put_u32(out, view.caret_pos);
    put_segment_vec(out, &view.segments);
    put_u16(out, view.focused_segment);
    put_str_vec(out, &view.candidates);
    put_str_vec(out, &view.candidate_annotations);
    put_u16(out, view.selected_idx);
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "length overflow while decoding IPC payload".to_string())?;
        if end > self.buf.len() {
            return Err(format!(
                "truncated IPC payload: need {n} bytes at offset {}, total {}",
                self.pos,
                self.buf.len()
            ));
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn get_u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn get_bool(&mut self) -> Result<bool, String> {
        match self.get_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(format!("invalid bool byte: {other:#x}")),
        }
    }

    fn get_u16(&mut self) -> Result<u16, String> {
        let bytes = self.take(2)?;
        let mut arr = [0u8; 2];
        arr.copy_from_slice(bytes);
        Ok(u16::from_le_bytes(arr))
    }

    fn get_u32(&mut self) -> Result<u32, String> {
        let bytes = self.take(4)?;
        let mut arr = [0u8; 4];
        arr.copy_from_slice(bytes);
        Ok(u32::from_le_bytes(arr))
    }

    fn get_u64(&mut self) -> Result<u64, String> {
        let bytes = self.take(8)?;
        let mut arr = [0u8; 8];
        arr.copy_from_slice(bytes);
        Ok(u64::from_le_bytes(arr))
    }

    fn get_token(&mut self) -> Result<[u8; 32], String> {
        let bytes = self.take(32)?;
        let mut arr = [0u8; 32];
        arr.copy_from_slice(bytes);
        Ok(arr)
    }

    fn get_str(&mut self) -> Result<String, String> {
        let len = self.get_u32()? as usize;
        if len > MAX_FRAME_LEN || len > self.remaining() {
            return Err(format!(
                "string length {len} exceeds limit or remaining payload ({})",
                self.remaining()
            ));
        }
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(|s| s.to_owned())
            .map_err(|e| format!("invalid UTF-8 string in IPC payload: {e}"))
    }

    fn get_opt_str(&mut self) -> Result<Option<String>, String> {
        match self.get_u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.get_str()?)),
            other => Err(format!("invalid Option tag byte: {other:#x}")),
        }
    }

    fn get_str_vec(&mut self) -> Result<Vec<String>, String> {
        let count = self.get_u32()? as usize;
        let max_by_remaining = self.remaining() / 4;
        if count > MAX_STR_VEC_LEN || count > max_by_remaining {
            return Err(format!(
                "string vector count {count} exceeds limit (max {MAX_STR_VEC_LEN}, remaining allows {max_by_remaining})"
            ));
        }
        let cap = count.min(max_by_remaining).min(MAX_STR_VEC_LEN);
        let mut out = Vec::with_capacity(cap);
        for _ in 0..count {
            out.push(self.get_str()?);
        }
        Ok(out)
    }

    fn get_segment(&mut self) -> Result<WireSegment, String> {
        Ok(WireSegment {
            display: self.get_str()?,
            reading: self.get_str()?,
        })
    }

    fn get_segment_vec(&mut self) -> Result<Vec<WireSegment>, String> {
        let count = self.get_u32()? as usize;
        // Each segment has two length-prefixed strings (minimum 8 bytes).
        let max_by_remaining = self.remaining() / 8;
        if count > MAX_SEGMENT_VEC_LEN || count > max_by_remaining {
            return Err(format!(
                "segment vector count {count} exceeds limit (max {MAX_SEGMENT_VEC_LEN}, remaining allows {max_by_remaining})"
            ));
        }
        let cap = count.min(max_by_remaining).min(MAX_SEGMENT_VEC_LEN);
        let mut out = Vec::with_capacity(cap);
        for _ in 0..count {
            out.push(self.get_segment()?);
        }
        Ok(out)
    }

    fn get_user_lex_entry(&mut self) -> Result<WireUserLexEntry, String> {
        Ok(WireUserLexEntry {
            raw_key: self.get_str()?,
            reading_hira: self.get_str()?,
            surface: self.get_str()?,
            pos: self.get_user_pos()?,
            comment: self.get_str()?,
            hits: self.get_u32()?,
        })
    }

    fn get_user_lex_vec(&mut self) -> Result<Vec<WireUserLexEntry>, String> {
        let count = self.get_u32()? as usize;
        // Each entry has 4 length-prefixed strings (16B) + u8 pos (1B) + u32 hits (4B) = min 21 bytes.
        let max_by_remaining = self.remaining() / 21;
        if count > MAX_USER_LEX_VEC_LEN || count > max_by_remaining {
            return Err(format!(
                "user lexicon vector count {count} exceeds limit (max {MAX_USER_LEX_VEC_LEN}, remaining allows {max_by_remaining})"
            ));
        }
        let cap = count.min(max_by_remaining).min(MAX_USER_LEX_VEC_LEN);
        let mut out = Vec::with_capacity(cap);
        for _ in 0..count {
            out.push(self.get_user_lex_entry()?);
        }
        Ok(out)
    }

    fn get_key(&mut self) -> Result<WireKey, String> {
        match self.get_u8()? {
            KEY_CHAR => {
                let code = self.get_u32()?;
                let ch = char::from_u32(code)
                    .ok_or_else(|| format!("invalid Unicode scalar value: {code:#x}"))?;
                Ok(WireKey::Char(ch))
            }
            KEY_BACKSPACE => Ok(WireKey::Backspace),
            KEY_SPACE => Ok(WireKey::Space),
            KEY_SHIFT_SPACE => Ok(WireKey::ShiftSpace),
            KEY_TAB => Ok(WireKey::Tab),
            KEY_ENTER => Ok(WireKey::Enter),
            KEY_ESCAPE => Ok(WireKey::Escape),
            KEY_F6 => Ok(WireKey::F6),
            KEY_F7 => Ok(WireKey::F7),
            KEY_F8 => Ok(WireKey::F8),
            KEY_F9 => Ok(WireKey::F9),
            KEY_F10 => Ok(WireKey::F10),
            KEY_COMMIT_HIRAGANA => Ok(WireKey::CommitHiragana),
            KEY_COMMIT_KATAKANA => Ok(WireKey::CommitKatakana),
            KEY_COMMIT_HALF_KATAKANA => Ok(WireKey::CommitHalfKatakana),
            KEY_COMMIT_FULL_ASCII => Ok(WireKey::CommitFullAscii),
            KEY_COMMIT_ASCII => Ok(WireKey::CommitAscii),
            KEY_TOGGLE_PREEDIT_LANG => Ok(WireKey::TogglePreeditLang),
            KEY_FORCE_JAPANESE => Ok(WireKey::ForceJapanese),
            KEY_SELECT => Ok(WireKey::Select(self.get_u8()?)),
            KEY_LEFT => Ok(WireKey::Left),
            KEY_RIGHT => Ok(WireKey::Right),
            KEY_SHIFT_LEFT => Ok(WireKey::ShiftLeft),
            KEY_SHIFT_RIGHT => Ok(WireKey::ShiftRight),
            KEY_HOME => Ok(WireKey::Home),
            KEY_END => Ok(WireKey::End),
            KEY_DELETE => Ok(WireKey::Delete),
            KEY_PAGE_UP => Ok(WireKey::PageUp),
            KEY_PAGE_DOWN => Ok(WireKey::PageDown),
            KEY_UP => Ok(WireKey::Up),
            KEY_DOWN => Ok(WireKey::Down),
            KEY_PARTIAL_COMMIT => Ok(WireKey::PartialCommit),
            KEY_UNDO_COMMIT => Ok(WireKey::UndoCommit),
            KEY_DELETE_HISTORY => Ok(WireKey::DeleteHistory),
            KEY_KANA_CHAR => {
                let code = self.get_u32()?;
                let ch = char::from_u32(code)
                    .ok_or_else(|| format!("invalid Unicode scalar value: {code:#x}"))?;
                Ok(WireKey::KanaChar(ch))
            }
            other => Err(format!("unknown WireKey tag: {other:#x}")),
        }
    }

    fn get_forced_mode(&mut self) -> Result<ForcedInputMode, String> {
        match self.get_u8()? {
            0 => Ok(ForcedInputMode::Auto),
            1 => Ok(ForcedInputMode::Hiragana),
            2 => Ok(ForcedInputMode::Katakana),
            3 => Ok(ForcedInputMode::HalfKatakana),
            other => Err(format!("invalid ForcedInputMode byte: {other:#x}")),
        }
    }

    fn get_input_method(&mut self) -> Result<WireInputMethod, String> {
        match self.get_u8()? {
            0 => Ok(WireInputMethod::Romaji),
            1 => Ok(WireInputMethod::JisKana),
            other => Err(format!("invalid WireInputMethod byte: {other:#x}")),
        }
    }

    fn get_keymap_preset(&mut self) -> Result<WireKeymapPreset, String> {
        match self.get_u8()? {
            0 => Ok(WireKeymapPreset::Halfcut),
            1 => Ok(WireKeymapPreset::MsIme),
            2 => Ok(WireKeymapPreset::Google),
            3 => Ok(WireKeymapPreset::Atok),
            other => Err(format!("invalid WireKeymapPreset byte: {other:#x}")),
        }
    }

    fn get_punctuation_style(&mut self) -> Result<WirePunctuationStyle, String> {
        match self.get_u8()? {
            0 => Ok(WirePunctuationStyle::ToutenKuten),
            1 => Ok(WirePunctuationStyle::CommaPeriod),
            2 => Ok(WirePunctuationStyle::ToutenPeriod),
            3 => Ok(WirePunctuationStyle::CommaKuten),
            other => Err(format!("invalid WirePunctuationStyle byte: {other:#x}")),
        }
    }

    fn get_space_width(&mut self) -> Result<WireSpaceWidth, String> {
        match self.get_u8()? {
            0 => Ok(WireSpaceWidth::Context),
            1 => Ok(WireSpaceWidth::Half),
            2 => Ok(WireSpaceWidth::Full),
            other => Err(format!("invalid WireSpaceWidth byte: {other:#x}")),
        }
    }

    fn get_user_pos(&mut self) -> Result<WireUserPos, String> {
        match self.get_u8()? {
            0 => Ok(WireUserPos::Noun),
            1 => Ok(WireUserPos::ProperNoun),
            2 => Ok(WireUserPos::SahenNoun),
            3 => Ok(WireUserPos::VerbGodanKa),
            4 => Ok(WireUserPos::VerbGodanGa),
            5 => Ok(WireUserPos::VerbGodanSa),
            6 => Ok(WireUserPos::VerbGodanTa),
            7 => Ok(WireUserPos::VerbGodanNa),
            8 => Ok(WireUserPos::VerbGodanBa),
            9 => Ok(WireUserPos::VerbGodanMa),
            10 => Ok(WireUserPos::VerbGodanRa),
            11 => Ok(WireUserPos::VerbGodanWa),
            12 => Ok(WireUserPos::VerbIchidan),
            13 => Ok(WireUserPos::AdjectiveI),
            14 => Ok(WireUserPos::AdjectiveNa),
            15 => Ok(WireUserPos::Adverb),
            16 => Ok(WireUserPos::Suppression),
            other => Err(format!("invalid WireUserPos byte: {other:#x}")),
        }
    }

    fn get_config(&mut self) -> Result<WireImeConfig, String> {
        Ok(WireImeConfig {
            live_conversion: self.get_bool()?,
            auto_jpen: self.get_bool()?,
            prediction_enabled: self.get_bool()?,
            special_convert_enabled: self.get_bool()?,
            incognito_mode: self.get_bool()?,
            initial_ime_enabled: self.get_bool()?,
            ctrl_double_tap_teach: self.get_bool()?,
            input_method: self.get_input_method()?,
            keymap_preset: self.get_keymap_preset()?,
            punctuation_style: self.get_punctuation_style()?,
            space_width: self.get_space_width()?,
            show_annotations: self.get_bool()?,
            candidates_per_page: self.get_u8()?,
            excluded_apps: self.get_str_vec()?,
        })
    }

    fn get_view(&mut self) -> Result<WireImeView, String> {
        Ok(WireImeView {
            composing: self.get_bool()?,
            selecting: self.get_bool()?,
            is_prediction: self.get_bool()?,
            raw_preedit: self.get_str()?,
            display_preedit: self.get_str()?,
            caret_pos: self.get_u32()?,
            segments: self.get_segment_vec()?,
            focused_segment: self.get_u16()?,
            candidates: self.get_str_vec()?,
            candidate_annotations: self.get_str_vec()?,
            selected_idx: self.get_u16()?,
        })
    }

    fn finish(self) -> Result<(), String> {
        if self.pos != self.buf.len() {
            return Err(format!(
                "trailing bytes in IPC payload: {} extra",
                self.buf.len() - self.pos
            ));
        }
        Ok(())
    }
}

pub fn encode_request(req: &IpcRequest) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    match req {
        IpcRequest::Ping => put_u8(&mut out, REQ_PING),
        IpcRequest::Authenticate { token } => {
            put_u8(&mut out, REQ_AUTHENTICATE);
            out.extend_from_slice(token);
        }
        IpcRequest::HandleKey { client_id, key } => {
            put_u8(&mut out, REQ_HANDLE_KEY);
            put_u64(&mut out, *client_id);
            put_key(&mut out, *key);
        }
        IpcRequest::ConvertOnce { raw_keys, top_k } => {
            put_u8(&mut out, REQ_CONVERT_ONCE);
            put_str(&mut out, raw_keys);
            put_u8(&mut out, *top_k);
        }
        IpcRequest::CommitExplicit {
            raw_keys,
            committed_text,
        } => {
            put_u8(&mut out, REQ_COMMIT_EXPLICIT);
            put_str(&mut out, raw_keys);
            put_str(&mut out, committed_text);
        }
        IpcRequest::ResetPreedit { client_id } => {
            put_u8(&mut out, REQ_RESET_PREEDIT);
            put_u64(&mut out, *client_id);
        }
        IpcRequest::SetSurroundingText {
            client_id,
            before,
            after,
        } => {
            put_u8(&mut out, REQ_SET_SURROUNDING_TEXT);
            put_u64(&mut out, *client_id);
            put_str(&mut out, before);
            put_str(&mut out, after);
        }
        IpcRequest::SetClientIncognito {
            client_id,
            incognito,
        } => {
            put_u8(&mut out, REQ_SET_CLIENT_INCOGNITO);
            put_u64(&mut out, *client_id);
            put_bool(&mut out, *incognito);
        }
        IpcRequest::Reconvert { client_id, surface } => {
            put_u8(&mut out, REQ_RECONVERT);
            put_u64(&mut out, *client_id);
            put_str(&mut out, surface);
        }
        IpcRequest::DeleteCandidateHistory { reading, surface } => {
            put_u8(&mut out, REQ_DELETE_CANDIDATE_HISTORY);
            put_str(&mut out, reading);
            put_str(&mut out, surface);
        }
        IpcRequest::ResetLearning => put_u8(&mut out, REQ_RESET_LEARNING),
        IpcRequest::ResetSession => put_u8(&mut out, REQ_RESET_SESSION),
        IpcRequest::GetStats => put_u8(&mut out, REQ_GET_STATS),
        IpcRequest::SaveDelta { path } => {
            put_u8(&mut out, REQ_SAVE_DELTA);
            put_str(&mut out, path);
        }
        IpcRequest::Shutdown => put_u8(&mut out, REQ_SHUTDOWN),
        IpcRequest::GetDaemonInfo => put_u8(&mut out, REQ_GET_DAEMON_INFO),
        IpcRequest::ReloadModel { model_path } => {
            put_u8(&mut out, REQ_RELOAD_MODEL);
            put_opt_str(&mut out, model_path);
        }
        IpcRequest::GetImeMode => put_u8(&mut out, REQ_GET_IME_MODE),
        IpcRequest::SetImeMode {
            live_conversion,
            auto_jpen,
        } => {
            put_u8(&mut out, REQ_SET_IME_MODE);
            put_bool(&mut out, *live_conversion);
            put_bool(&mut out, *auto_jpen);
        }
        IpcRequest::TeachCommit {
            raw_keys,
            committed_text,
        } => {
            put_u8(&mut out, REQ_TEACH_COMMIT);
            put_str(&mut out, raw_keys);
            put_str(&mut out, committed_text);
        }
        IpcRequest::RestorePreedit {
            client_id,
            raw_keys,
        } => {
            put_u8(&mut out, REQ_RESTORE_PREEDIT);
            put_u64(&mut out, *client_id);
            put_str(&mut out, raw_keys);
        }
        IpcRequest::GetForcedInputMode => put_u8(&mut out, REQ_GET_FORCED_INPUT_MODE),
        IpcRequest::SetForcedInputMode { mode } => {
            put_u8(&mut out, REQ_SET_FORCED_INPUT_MODE);
            put_forced_mode(&mut out, *mode);
        }
        IpcRequest::GetConfig => put_u8(&mut out, REQ_GET_CONFIG),
        IpcRequest::SetConfig(cfg) => {
            put_u8(&mut out, REQ_SET_CONFIG);
            put_config(&mut out, cfg);
        }
        IpcRequest::ListUserLexicon => put_u8(&mut out, REQ_LIST_USER_LEXICON),
        IpcRequest::AddUserLexiconEntry {
            raw_key,
            reading_hira,
            surface,
            pos,
            comment,
        } => {
            put_u8(&mut out, REQ_ADD_USER_LEXICON_ENTRY);
            put_str(&mut out, raw_key);
            put_str(&mut out, reading_hira);
            put_str(&mut out, surface);
            put_user_pos(&mut out, *pos);
            put_str(&mut out, comment);
        }
        IpcRequest::RemoveUserLexiconEntry {
            reading_or_raw,
            surface,
        } => {
            put_u8(&mut out, REQ_REMOVE_USER_LEXICON_ENTRY);
            put_str(&mut out, reading_or_raw);
            put_str(&mut out, surface);
        }
        IpcRequest::ImportUserLexicon { content } => {
            put_u8(&mut out, REQ_IMPORT_USER_LEXICON);
            put_str(&mut out, content);
        }
        IpcRequest::ExportUserLexicon { format } => {
            put_u8(&mut out, REQ_EXPORT_USER_LEXICON);
            put_str(&mut out, format);
        }
    }
    out
}

pub fn decode_request(buf: &[u8]) -> Result<IpcRequest, String> {
    let mut cur = Cursor::new(buf);
    let tag = cur.get_u8()?;
    let req = match tag {
        REQ_PING => IpcRequest::Ping,
        REQ_AUTHENTICATE => IpcRequest::Authenticate {
            token: cur.get_token()?,
        },
        REQ_HANDLE_KEY => IpcRequest::HandleKey {
            client_id: cur.get_u64()?,
            key: cur.get_key()?,
        },
        REQ_CONVERT_ONCE => IpcRequest::ConvertOnce {
            raw_keys: cur.get_str()?,
            top_k: cur.get_u8()?,
        },
        REQ_COMMIT_EXPLICIT => IpcRequest::CommitExplicit {
            raw_keys: cur.get_str()?,
            committed_text: cur.get_str()?,
        },
        REQ_RESET_PREEDIT => IpcRequest::ResetPreedit {
            client_id: cur.get_u64()?,
        },
        REQ_SET_SURROUNDING_TEXT => IpcRequest::SetSurroundingText {
            client_id: cur.get_u64()?,
            before: cur.get_str()?,
            after: cur.get_str()?,
        },
        REQ_SET_CLIENT_INCOGNITO => IpcRequest::SetClientIncognito {
            client_id: cur.get_u64()?,
            incognito: cur.get_bool()?,
        },
        REQ_RECONVERT => IpcRequest::Reconvert {
            client_id: cur.get_u64()?,
            surface: cur.get_str()?,
        },
        REQ_DELETE_CANDIDATE_HISTORY => IpcRequest::DeleteCandidateHistory {
            reading: cur.get_str()?,
            surface: cur.get_str()?,
        },
        REQ_RESET_LEARNING => IpcRequest::ResetLearning,
        REQ_RESET_SESSION => IpcRequest::ResetSession,
        REQ_GET_STATS => IpcRequest::GetStats,
        REQ_SAVE_DELTA => IpcRequest::SaveDelta {
            path: cur.get_str()?,
        },
        REQ_SHUTDOWN => IpcRequest::Shutdown,
        REQ_GET_DAEMON_INFO => IpcRequest::GetDaemonInfo,
        REQ_RELOAD_MODEL => IpcRequest::ReloadModel {
            model_path: cur.get_opt_str()?,
        },
        REQ_GET_IME_MODE => IpcRequest::GetImeMode,
        REQ_SET_IME_MODE => IpcRequest::SetImeMode {
            live_conversion: cur.get_bool()?,
            auto_jpen: cur.get_bool()?,
        },
        REQ_TEACH_COMMIT => IpcRequest::TeachCommit {
            raw_keys: cur.get_str()?,
            committed_text: cur.get_str()?,
        },
        REQ_RESTORE_PREEDIT => IpcRequest::RestorePreedit {
            client_id: cur.get_u64()?,
            raw_keys: cur.get_str()?,
        },
        REQ_GET_FORCED_INPUT_MODE => IpcRequest::GetForcedInputMode,
        REQ_SET_FORCED_INPUT_MODE => IpcRequest::SetForcedInputMode {
            mode: cur.get_forced_mode()?,
        },
        REQ_GET_CONFIG => IpcRequest::GetConfig,
        REQ_SET_CONFIG => IpcRequest::SetConfig(cur.get_config()?),
        REQ_LIST_USER_LEXICON => IpcRequest::ListUserLexicon,
        REQ_ADD_USER_LEXICON_ENTRY => IpcRequest::AddUserLexiconEntry {
            raw_key: cur.get_str()?,
            reading_hira: cur.get_str()?,
            surface: cur.get_str()?,
            pos: cur.get_user_pos()?,
            comment: cur.get_str()?,
        },
        REQ_REMOVE_USER_LEXICON_ENTRY => IpcRequest::RemoveUserLexiconEntry {
            reading_or_raw: cur.get_str()?,
            surface: cur.get_str()?,
        },
        REQ_IMPORT_USER_LEXICON => IpcRequest::ImportUserLexicon {
            content: cur.get_str()?,
        },
        REQ_EXPORT_USER_LEXICON => IpcRequest::ExportUserLexicon {
            format: cur.get_str()?,
        },
        other => return Err(format!("unknown IpcRequest tag: {other:#x}")),
    };
    cur.finish()?;
    Ok(req)
}

pub fn encode_response(resp: &IpcResponse) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    match resp {
        IpcResponse::Pong => put_u8(&mut out, RESP_PONG),
        IpcResponse::KeyOutcome {
            pass_through,
            committed,
            view,
        } => {
            put_u8(&mut out, RESP_KEY_OUTCOME);
            put_bool(&mut out, *pass_through);
            put_opt_str(&mut out, committed);
            put_view(&mut out, view);
        }
        IpcResponse::Candidates(items) => {
            put_u8(&mut out, RESP_CANDIDATES);
            put_str_vec(&mut out, items);
        }
        IpcResponse::Stats {
            state_bytes,
            committed_clauses,
            zbt_updates,
            last_latency_us,
        } => {
            put_u8(&mut out, RESP_STATS);
            put_u64(&mut out, *state_bytes);
            put_u64(&mut out, *committed_clauses);
            put_u64(&mut out, *zbt_updates);
            put_u64(&mut out, *last_latency_us);
        }
        IpcResponse::DaemonInfo {
            version,
            model_path,
            preset,
            step,
            state_bytes,
            committed_clauses,
            zbt_updates,
        } => {
            put_u8(&mut out, RESP_DAEMON_INFO);
            put_str(&mut out, version);
            put_str(&mut out, model_path);
            put_str(&mut out, preset);
            put_u64(&mut out, *step);
            put_u64(&mut out, *state_bytes);
            put_u64(&mut out, *committed_clauses);
            put_u64(&mut out, *zbt_updates);
        }
        IpcResponse::ImeMode {
            live_conversion,
            auto_jpen,
        } => {
            put_u8(&mut out, RESP_IME_MODE);
            put_bool(&mut out, *live_conversion);
            put_bool(&mut out, *auto_jpen);
        }
        IpcResponse::ForcedInputMode(mode) => {
            put_u8(&mut out, RESP_FORCED_INPUT_MODE);
            put_forced_mode(&mut out, *mode);
        }
        IpcResponse::Config(cfg) => {
            put_u8(&mut out, RESP_CONFIG);
            put_config(&mut out, cfg);
        }
        IpcResponse::UserLexicon(entries) => {
            put_u8(&mut out, RESP_USER_LEXICON);
            put_user_lex_vec(&mut out, entries);
        }
        IpcResponse::ExportedText(text) => {
            put_u8(&mut out, RESP_EXPORTED_TEXT);
            put_str(&mut out, text);
        }
        IpcResponse::ImportedCount(count) => {
            put_u8(&mut out, RESP_IMPORTED_COUNT);
            put_u32(&mut out, *count);
        }
        IpcResponse::Ack => put_u8(&mut out, RESP_ACK),
        IpcResponse::Error(msg) => {
            put_u8(&mut out, RESP_ERROR);
            put_str(&mut out, msg);
        }
    }
    out
}

pub fn decode_response(buf: &[u8]) -> Result<IpcResponse, String> {
    let mut cur = Cursor::new(buf);
    let tag = cur.get_u8()?;
    let resp = match tag {
        RESP_PONG => IpcResponse::Pong,
        RESP_KEY_OUTCOME => IpcResponse::KeyOutcome {
            pass_through: cur.get_bool()?,
            committed: cur.get_opt_str()?,
            view: cur.get_view()?,
        },
        RESP_CANDIDATES => IpcResponse::Candidates(cur.get_str_vec()?),
        RESP_STATS => IpcResponse::Stats {
            state_bytes: cur.get_u64()?,
            committed_clauses: cur.get_u64()?,
            zbt_updates: cur.get_u64()?,
            last_latency_us: cur.get_u64()?,
        },
        RESP_DAEMON_INFO => IpcResponse::DaemonInfo {
            version: cur.get_str()?,
            model_path: cur.get_str()?,
            preset: cur.get_str()?,
            step: cur.get_u64()?,
            state_bytes: cur.get_u64()?,
            committed_clauses: cur.get_u64()?,
            zbt_updates: cur.get_u64()?,
        },
        RESP_IME_MODE => IpcResponse::ImeMode {
            live_conversion: cur.get_bool()?,
            auto_jpen: cur.get_bool()?,
        },
        RESP_FORCED_INPUT_MODE => IpcResponse::ForcedInputMode(cur.get_forced_mode()?),
        RESP_CONFIG => IpcResponse::Config(cur.get_config()?),
        RESP_USER_LEXICON => IpcResponse::UserLexicon(cur.get_user_lex_vec()?),
        RESP_EXPORTED_TEXT => IpcResponse::ExportedText(cur.get_str()?),
        RESP_IMPORTED_COUNT => IpcResponse::ImportedCount(cur.get_u32()?),
        RESP_ACK => IpcResponse::Ack,
        RESP_ERROR => IpcResponse::Error(cur.get_str()?),
        other => return Err(format!("unknown IpcResponse tag: {other:#x}")),
    };
    cur.finish()?;
    Ok(resp)
}

pub fn write_frame<W: Write>(w: &mut W, payload: &[u8]) -> io::Result<()> {
    if payload.len() > MAX_FRAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "IPC frame payload length {} exceeds MAX_FRAME_LEN ({MAX_FRAME_LEN})",
                payload.len()
            ),
        ));
    }
    let len = payload.len() as u32;
    let mut header = [0u8; 8];
    header[0..4].copy_from_slice(&IPC_MAGIC);
    header[4..8].copy_from_slice(&len.to_le_bytes());
    w.write_all(&header)?;
    w.write_all(payload)?;
    w.flush()
}

pub fn read_frame<R: Read>(r: &mut R) -> io::Result<Vec<u8>> {
    let mut header = [0u8; 8];
    r.read_exact(&mut header)?;
    if header[0..4] != IPC_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid IPC magic header: {:?}", &header[0..4]),
        ));
    }
    let mut len_bytes = [0u8; 4];
    len_bytes.copy_from_slice(&header[4..8]);
    let len = u32::from_le_bytes(len_bytes) as usize;
    if len > MAX_FRAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("IPC frame length {len} exceeds MAX_FRAME_LEN ({MAX_FRAME_LEN})"),
        ));
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload)?;
    Ok(payload)
}
