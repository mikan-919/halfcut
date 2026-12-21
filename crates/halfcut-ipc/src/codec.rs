#![forbid(unsafe_code)]

use std::io::{self, Read, Write};

use crate::{
    ForcedInputMode, IPC_MAGIC, IpcRequest, IpcResponse, MAX_FRAME_LEN, WireImeView, WireKey,
};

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

const RESP_PONG: u8 = 0x81;
const RESP_KEY_OUTCOME: u8 = 0x82;
const RESP_CANDIDATES: u8 = 0x83;
const RESP_STATS: u8 = 0x84;
const RESP_ACK: u8 = 0x85;
const RESP_ERROR: u8 = 0x86;
const RESP_DAEMON_INFO: u8 = 0x87;
const RESP_IME_MODE: u8 = 0x88;
const RESP_FORCED_INPUT_MODE: u8 = 0x89;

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

fn put_forced_mode(out: &mut Vec<u8>, mode: ForcedInputMode) {
    let tag = match mode {
        ForcedInputMode::Auto => 0,
        ForcedInputMode::Hiragana => 1,
        ForcedInputMode::Katakana => 2,
        ForcedInputMode::HalfKatakana => 3,
    };
    put_u8(out, tag);
}

fn put_u8(out: &mut Vec<u8>, v: u8) {
    out.push(v);
}

fn put_bool(out: &mut Vec<u8>, v: bool) {
    out.push(u8::from(v));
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
    }
}

fn put_view(out: &mut Vec<u8>, view: &WireImeView) {
    put_bool(out, view.composing);
    put_bool(out, view.selecting);
    put_str(out, &view.raw_preedit);
    put_str(out, &view.display_preedit);
    put_str_vec(out, &view.candidates);
    put_u8(out, view.selected_idx);
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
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

    fn get_str(&mut self) -> Result<String, String> {
        let len = self.get_u32()? as usize;
        if len > MAX_FRAME_LEN {
            return Err(format!("string length {len} exceeds MAX_FRAME_LEN"));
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
        if count > MAX_FRAME_LEN / 4 {
            return Err(format!("string vector count {count} exceeds limit"));
        }
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            out.push(self.get_str()?);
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

    fn get_view(&mut self) -> Result<WireImeView, String> {
        let composing = self.get_bool()?;
        let selecting = self.get_bool()?;
        let raw_preedit = self.get_str()?;
        let display_preedit = self.get_str()?;
        let candidates = self.get_str_vec()?;
        let selected_idx = self.get_u8()?;
        Ok(WireImeView {
            composing,
            selecting,
            raw_preedit,
            display_preedit,
            candidates,
            selected_idx,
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
        IpcRequest::HandleKey { client_id, key } => {
            put_u8(&mut out, REQ_HANDLE_KEY);
            put_u32(&mut out, *client_id);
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
            put_u32(&mut out, *client_id);
        }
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
            put_u32(&mut out, *client_id);
            put_str(&mut out, raw_keys);
        }
        IpcRequest::GetForcedInputMode => put_u8(&mut out, REQ_GET_FORCED_INPUT_MODE),
        IpcRequest::SetForcedInputMode { mode } => {
            put_u8(&mut out, REQ_SET_FORCED_INPUT_MODE);
            put_forced_mode(&mut out, *mode);
        }
    }
    out
}

pub fn decode_request(buf: &[u8]) -> Result<IpcRequest, String> {
    let mut cur = Cursor::new(buf);
    let tag = cur.get_u8()?;
    let req = match tag {
        REQ_PING => IpcRequest::Ping,
        REQ_HANDLE_KEY => IpcRequest::HandleKey {
            client_id: cur.get_u32()?,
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
            client_id: cur.get_u32()?,
        },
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
            client_id: cur.get_u32()?,
            raw_keys: cur.get_str()?,
        },
        REQ_GET_FORCED_INPUT_MODE => IpcRequest::GetForcedInputMode,
        REQ_SET_FORCED_INPUT_MODE => IpcRequest::SetForcedInputMode {
            mode: cur.get_forced_mode()?,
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
